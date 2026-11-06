//! Proof that no effect allocates or frees on the audio thread. A counting global allocator
//! counts every allocation, reallocation and free made while the thread is marked as audio code
//! (`engine::rt`, on through the `rt-check` feature). Each effect is prepared first (that may
//! allocate), then processes blocks of different sizes with parameter events, automation lanes,
//! a sidechain, a reset and a tempo change, all inside the marked section.
//!
//! The pitch shifter's C++ library (Signalsmith) allocates through C++ `new`, which the Rust
//! allocator does not see. With the `rt-check` feature (switched on for the tests) the C++ wrapper
//! replaces `operator new` and `delete` with counting versions, and this test reads those
//! counts too.
//!
//! Run: cargo test -p music-dsp --test rt_alloc

use dsp::catalog;
use dsp::testutil::*;
use engine::device::{Device, Event, ParamLane, ProcessCtx};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

struct Counting;

static RT_ALLOCS: AtomicU64 = AtomicU64::new(0);
static RT_FREES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if engine::rt::in_audio_code() {
            RT_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.alloc(l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if engine::rt::in_audio_code() {
            RT_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.alloc_zeroed(l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if engine::rt::in_audio_code() {
            RT_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.realloc(p, l, n)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if engine::rt::in_audio_code() {
            RT_FREES.fetch_add(1, Ordering::Relaxed);
        }
        System.dealloc(p, l)
    }
}

extern "C" {
    fn dsp_cpp_rt_enter();
    fn dsp_cpp_rt_leave();
    fn dsp_cpp_alloc_count() -> u64;
    fn dsp_cpp_free_count() -> u64;
    fn dsp_cpp_test_alloc();
}

#[global_allocator]
static A: Counting = Counting;

/// The counters are global, so the two tests must not run at the same time: the first test's own
/// allocation would show up in the second one's count.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn the_counter_sees_an_allocation_in_audio_code() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let before = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
    engine::rt::enter();
    let v = std::hint::black_box(vec![1u8; 100]);
    drop(v);
    engine::rt::leave();
    let after = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
    assert!(after.0 > before.0 && after.1 > before.1);
    // and the C++ counter sees a C++ allocation
    let c0 = unsafe { (dsp_cpp_alloc_count(), dsp_cpp_free_count()) };
    unsafe {
        dsp_cpp_rt_enter();
        dsp_cpp_test_alloc();
        dsp_cpp_rt_leave();
    }
    let c1 = unsafe { (dsp_cpp_alloc_count(), dsp_cpp_free_count()) };
    assert!(c1.0 > c0.0 && c1.1 > c0.1, "the C++ counter does not see operator new");
}

#[test]
fn no_effect_touches_the_heap_while_processing() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let sr = 96000.0;
    let max = 512;
    let total = 96000usize;
    let x = noise(0.5, 1, total);
    let sc = noise(0.5, 2, total);
    let names: Vec<&str> = catalog().into_iter().map(|(n, _)| n).collect();
    for name in names {
        let (_, c) = catalog().into_iter().find(|(n, _)| *n == name).unwrap();
        let mut d: Box<dyn Device> = c();
        d.prepare(sr, max);
        let params = d.params();
        let mut out = [vec![0f32; max], vec![0f32; max]];
        let mut t = transport(sr, 120.0);
        let mut events: Vec<Event> = Vec::with_capacity(64);
        let lanes_vals: Vec<(u32, Vec<f32>)> = params.iter().take(4).map(|p| (p.id, vec![p.clamp(0.5 * (p.min + p.max)) as f32; max])).collect();
        let mut rng = dsp::common::Rng::new(5);
        let all_lanes: Vec<ParamLane> = lanes_vals.iter().map(|(id, v)| ParamLane { id: *id, values: &v[..] }).collect();
        let mut lanes: Vec<ParamLane> = Vec::with_capacity(8);
        let sizes = [256usize, 1, 17, 512, 64, 333];
        let (a0, f0) = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
        let mut pos = 0;
        let mut k = 0;
        let (ca0, cf0) = unsafe { (dsp_cpp_alloc_count(), dsp_cpp_free_count()) };
        engine::rt::enter();
        unsafe { dsp_cpp_rt_enter() };
        while pos + 512 <= total {
            let m = sizes[k % sizes.len()];
            events.clear();
            // a change for every parameter at a random frame
            for p in &params {
                let u = 0.5 + 0.5 * rng.next_f32() as f64;
                events.push(Event::Param { offset: (k as u32 * 7 + p.id) % m as u32, id: p.id, value: p.clamp(p.min + u * (p.max - p.min)) });
            }
            events.sort_unstable_by_key(|e| match e {
                Event::Param { offset, .. } => *offset,
                _ => 0,
            });
            lanes.clear();
            if k % 3 == 0 {
                for l in &all_lanes {
                    lanes.push(ParamLane { id: l.id, values: &l.values[..m] });
                }
            }
            t.bpm = 90.0 + (k % 5) as f64 * 20.0;
            let (ol, or) = out.split_at_mut(1);
            d.process(ProcessCtx {
                frames: m,
                input: [&x[0][pos..pos + m], &x[1][pos..pos + m]],
                output: [&mut ol[0][..m], &mut or[0][..m]],
                sidechain: if k % 2 == 0 { Some([&sc[0][pos..pos + m], &sc[1][pos..pos + m]]) } else { None },
                events: &events,
                automation: &lanes,
                transport: &t,
            });
            if k % 40 == 39 {
                d.reset();
            }
            pos += m;
            k += 1;
        }
        unsafe { dsp_cpp_rt_leave() };
        engine::rt::leave();
        let (ca1, cf1) = unsafe { (dsp_cpp_alloc_count(), dsp_cpp_free_count()) };
        let (a1, f1) = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
        println!(
            "{name:<8} {k} blocks, Rust {} allocations {} frees, C++ {} allocations {} frees on the audio thread",
            a1 - a0,
            f1 - f0,
            ca1 - ca0,
            cf1 - cf0
        );
        assert_eq!((a1 - a0, f1 - f0), (0, 0), "{name} allocated or freed while processing");
        assert_eq!((ca1 - ca0, cf1 - cf0), (0, 0), "{name} used C++ new or delete while processing");
    }
}
