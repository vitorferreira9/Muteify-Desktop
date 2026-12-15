//! Gives the program its icon and the details Windows shows about it.

fn main() {
    println!("cargo:rerun-if-changed=installer/muteify.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("installer/muteify.ico")
        .set("ProductName", "Muteify")
        .set("FileDescription", "Muteify")
        .compile()
        .expect("the icon and version details compile");
}
