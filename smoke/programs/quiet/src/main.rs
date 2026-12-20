// The start-up and exit of `empty` with a positive check: no output (so no console window), only
// a marker built at run time in a heap block that is leaked. main then sleeps 3 s, so the runner
// finds the marker in guest RAM while the program still runs (on the Plus the Finder reuses the
// application heap at once after the exit), and returns (exit, _exit, ExitToShell, with no
// prompt): the screenshot, taken --settle seconds after the verdict, must show the Finder.
fn main() {
    let marker = format!("std-libc quiet {}", std::hint::black_box(6) * 7);
    std::mem::forget(std::hint::black_box(marker));
    std::thread::sleep(std::time::Duration::from_secs(3));
}
