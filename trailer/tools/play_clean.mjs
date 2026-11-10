// The action for a playback take: reopen the song while the recorder already runs (starting the
// recorder can make a plugin miss a block, and that error stays in the status bar), then play.
//   node shoot.mjs <take> play_clean.mjs <name> [bars] [tail]
import { spawnSync } from "node:child_process";

const run = (file, args) => spawnSync(process.execPath, [file, ...args], { stdio: "inherit" }).status;
if (run("reopen.mjs", [])) process.exit(1);
await new Promise((r) => setTimeout(r, 5000));
spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "priority.ps1"], { stdio: "inherit" });
await new Promise((r) => setTimeout(r, 1500));
process.exit(run("take_play.mjs", process.argv.slice(2)) ?? 0);
