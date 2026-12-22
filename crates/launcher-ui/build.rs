fn main() {
    slint_build::compile("ui/app.slint").expect("Failed to compile Slint UI");

    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=../../packaging/icons/redlaunch.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/icons/redlaunch.ico");
        res.set("ProductName", "RedLaunch");
        res.set("FileDescription", "RedLaunch — Rust Minecraft Launcher");
        res.compile().expect("Failed to embed Windows application icon");
    }
}
