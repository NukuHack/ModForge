fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icons/modforge.ico");
        let _ = res.compile();
    }
    println!("cargo:rerun-if-changed=../../assets/icons/modforge.ico");
}
