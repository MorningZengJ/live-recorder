fn main() {
    // Relink the binary and its embedded resources when app icons change.
    println!("cargo:rerun-if-changed=icons");
    tauri_build::build()
}
