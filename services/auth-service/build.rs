fn main() {
    println!("cargo:rerun-if-changed=src/desktop_peer.c");
    cc::Build::new()
        .file("src/desktop_peer.c")
        .compile("desktop_peer");
}
