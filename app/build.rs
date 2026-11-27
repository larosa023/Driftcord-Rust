fn main() {
    // Embed the app icon and version info into Driftcord.exe on Windows.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../assets/driftcord.ico");
        res.set("ProductName", "Driftcord");
        res.set("FileDescription", "Driftcord");
        let _ = res.compile();
    }
}
