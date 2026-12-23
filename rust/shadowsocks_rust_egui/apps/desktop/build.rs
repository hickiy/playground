fn main() {
    println!("cargo:rerun-if-changed=../../assets/ss-client.ico");

    #[cfg(windows)]
    {
        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned());
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../../assets/ss-client.ico");
        resource.set("FileDescription", "SS Client");
        resource.set("ProductName", "SS Client");
        resource.set("FileVersion", &version);
        resource.set("ProductVersion", &version);
        resource.set("CompanyName", "SS Client Contributors");
        resource.set(
            "LegalCopyright",
            "Copyright (c) 2026 SS Client Contributors",
        );
        resource
            .compile()
            .expect("failed to compile Windows application resources");
    }
}
