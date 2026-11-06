//! Worker threads for the audio thread: `run(count, job)` processes items 0..count on the
//! workers and the calling thread, and returns when all are done. No allocation, no locks: one
//! atomic word holds (generation, count, next item); workers that find no work spin a little,
//! then sleep until the next `run` wakes them.

use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

const NEXT_BITS: u32 = 20;
const COUNT_BITS: u32 = 20;
const MASK: u64 = (1 << NEXT_BITS) - 1;

type JobFn = unsafe fn(*const (), usize);

struct Shared {
    /// gen << 40 | count << 20 | next
    state: AtomicU64,
    job_fn: AtomicPtr<()>,
    job_ctx: AtomicPtr<()>,
    done: AtomicUsize,
    quit: AtomicBool,
}

pub struct Pool {
    shared: Arc<Shared>,
    threads: Vec<(JoinHandle<()>, Thread)>,
    gen: u64,
}

fn pack(gen: u64, count: u64, next: u64) -> u64 {
    (gen << (NEXT_BITS + COUNT_BITS)) | (count << NEXT_BITS) | next
}

fn unpack(w: u64) -> (u64, u64, u64) {
    (w >> (NEXT_BITS + COUNT_BITS), (w >> NEXT_BITS) & MASK, w & MASK)
}

/// Take items of the job in `w`'s generation until none are left. Returns how many it did.
unsafe fn work(sh: &Shared, gen: u64) -> usize {
    let mut did = 0;
    loop {
        let w = sh.state.load(Ordering::Acquire);
        let (g, count, next) = unpack(w);
        if g != gen || next >= count {
            return did;
        }
        if sh.state.compare_exchange_weak(w, w + 1, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            let f: JobFn = std::mem::transmute(sh.job_fn.load(Ordering::Acquire));
            let ctx = sh.job_ctx.load(Ordering::Acquire) as *const ();
            crate::rt::enter();
            f(ctx, next as usize);
            crate::rt::leave();
            sh.done.fetch_add(1, Ordering::Release);
            did += 1;
        }
    }
}

impl Pool {
    /// `threads` workers besides the calling thread.
    pub fn new(threads: usize) -> Pool {
        let shared = Arc::new(Shared { state: AtomicU64::new(0), job_fn: AtomicPtr::new(std::ptr::null_mut()), job_ctx: AtomicPtr::new(std::ptr::null_mut()), done: AtomicUsize::new(0), quit: AtomicBool::new(false) });
        let mut v = vec![];
        for k in 0..threads {
            let sh = shared.clone();
            let h = std::thread::Builder::new()
                .name(format!("engine-worker-{k}"))
                .spawn(move || {
                    raise_priority();
                    let mut seen = 0u64;
                    loop {
                        if sh.quit.load(Ordering::Acquire) {
                            return;
                        }
                        let (g, _, _) = unpack(sh.state.load(Ordering::Acquire));
                        if g != seen {
                            seen = g;
                            unsafe { work(&sh, g) };
                            continue;
                        }
                        // spin about 200 us after the last job, then sleep until woken
                        let t = Instant::now();
                        let mut woke = false;
                        while t.elapsed() < Duration::from_micros(200) {
                            std::hint::spin_loop();
                            if unpack(sh.state.load(Ordering::Acquire)).0 != seen || sh.quit.load(Ordering::Acquire) {
                                woke = true;
                                break;
                            }
                        }
                        if !woke {
                            std::thread::park_timeout(Duration::from_millis(20));
                        }
                    }
                })
                .expect("start an engine worker");
            let t = h.thread().clone();
            v.push((h, t));
        }
        Pool { shared, threads: v, gen: 0 }
    }

    pub fn threads(&self) -> usize {
        self.threads.len()
    }

    /// Run f(ctx, i) for i in 0..count, spread over the workers and this thread.
    ///
    /// # Safety
    /// `f` must be safe to call from any thread with `ctx` for every i at once, and `ctx` must
    /// stay valid until `run` returns.
    pub unsafe fn run(&mut self, count: usize, f: JobFn, ctx: *const ()) {
        if count == 0 {
            return;
        }
        assert!(count < (1 << COUNT_BITS));
        self.gen = (self.gen + 1) & ((1 << 24) - 1);
        if self.gen == 0 {
            self.gen = 1;
        }
        let sh = &*self.shared;
        sh.job_fn.store(f as *mut (), Ordering::Release);
        sh.job_ctx.store(ctx as *mut (), Ordering::Release);
        sh.done.store(0, Ordering::Release);
        sh.state.store(pack(self.gen, count as u64, 0), Ordering::Release);
        for (_, t) in &self.threads {
            t.unpark();
        }
        work(sh, self.gen);
        while sh.done.load(Ordering::Acquire) < count {
            std::hint::spin_loop();
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Release);
        for (h, t) in self.threads.drain(..) {
            t.unpark();
            let _ = h.join();
        }
    }
}

/// Run the calling thread at time-critical priority (Windows; elsewhere it does nothing).
#[cfg(windows)]
pub fn raise_priority() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
}

#[cfg(not(windows))]
pub fn raise_priority() {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    unsafe fn bump(ctx: *const (), i: usize) {
        let v = &*(ctx as *const Vec<AtomicU32>);
        v[i].fetch_add(1, Ordering::Relaxed);
    }

    #[test]
    fn every_item_runs_once_per_run() {
        let mut p = Pool::new(4);
        let v: Vec<AtomicU32> = (0..37).map(|_| AtomicU32::new(0)).collect();
        for _ in 0..2000 {
            unsafe { p.run(v.len(), bump, &v as *const _ as *const ()) };
        }
        assert!(v.iter().all(|x| x.load(Ordering::Relaxed) == 2000));
    }
}
