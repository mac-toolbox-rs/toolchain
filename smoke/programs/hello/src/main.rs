// println through the C library's console (write(1) -> the console window), then a normal return
// from main (exit, atexit, the console's "Finished" prompt). Marker "std-libc hello 42", computed
// at run time and leaked so that it stays in RAM after main returns.
fn main() {
    println!("Hello");
    let marker = format!("std-libc hello {}", std::hint::black_box(6) * 7);
    println!("{marker}");
    std::mem::forget(marker);
}
