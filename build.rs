#[cfg(target_os = "windows")]
extern crate winresource;

fn main() {
  // Read the *target* OS (not the host!) from Cargo’s env vars.
  let target_os = std::env::var("CARGO_CFG_TARGET_OS").expect("CARGO_CFG_TARGET_OS must be set by Cargo");

  if target_os == "windows" {
    // On Windows, embed the .ico via winres
    // res/icons/icon.ico is generated from res/icons/logo.svg, the same mark the
    // window itself uses, so the taskbar / Explorer icon matches the running app
    // rather than an older one.  Windows will not take an SVG for an application
    // icon, hence the container.  Regenerate it when the logo changes.
    let mut res = winresource::WindowsResource::new();
    // Use forward slashes—Rust will normalize for Windows at compile time
    res.set_icon("res/icons/icon.ico");
    res.compile().expect("failed to compile Windows resources")
  } else {
    // On non‑Windows targets, emit a warning but continue building
    println!("cargo:warning=Skipping Windows resources on target OS `{}`", target_os);
  }

  // Always rerun if build.rs changes
  println!("cargo:rerun-if-changed=build.rs");
}
