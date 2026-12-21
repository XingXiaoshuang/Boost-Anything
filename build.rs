// 统一程序属性、安装包及通知区使用的图标，资源 ID 1 由 Win32 外壳加载。
fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=Boost-Anything.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    winresource::WindowsResource::new()
        .set_manifest_file("app.manifest")
        .set_icon("Boost-Anything.ico")
        .set("ProductName", "Boost-Anything")
        .set("FileDescription", "Boost-Anything 内存加速球")
        .set("OriginalFilename", "Boost-Anything.exe")
        .compile()
}
