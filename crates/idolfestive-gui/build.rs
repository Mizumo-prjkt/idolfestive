fn main() {
    println!("cargo:rerun-if-changed=../../packaging/icons/idolfestive.ico");
    println!("cargo:rerun-if-changed=../../packaging/icons/idolfestive-64.png");
    println!("cargo:rerun-if-changed=../../packaging/icons/idolfestive-128.png");

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/icons/idolfestive.ico");
        res.set("ProductName", "IdolFestive Control Panel");
        res.set("FileDescription", "IdolFestive SIFAS Private Server Control Panel");
        if let Err(err) = res.compile() {
            println!("cargo:warning=Could not embed Windows icon resource: {err}");
        }
    }
}
