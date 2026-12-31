fn main() {
    println!("cargo:rerun-if-env-changed=DOCS_RS");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=cbindgen.toml");
    println!("cargo:rerun-if-changed=Cargo.toml");

    // docs.rs mounts the source directory read-only and does not need the header.
    if std::env::var_os("DOCS_RS").is_some() {
        return;
    }

    // Generate C header file in target dir
    cbindgen::generate(".")
        .expect("Header Generation failed.")
        .write_to_file("target/cantarasonglib.h");
}
