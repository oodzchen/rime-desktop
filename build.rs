fn main() {
    slint_build::compile("ui/app.slint").expect("Failed to compile Slint UI");

    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icons/rime-desktop.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icons/rime-desktop.ico");
        res.set("ProductName", "Rime Desktop");
        res.set("FileDescription", "裘钟 - Rime 输入法可视化配置工具");
        res.set("LegalCopyright", "Copyright (c) 2026 Kholin");
        if let Err(err) = res.compile() {
            println!("cargo:warning=winresource compile skipped: {err}");
        }
    }
}
