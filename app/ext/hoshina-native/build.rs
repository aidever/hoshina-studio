fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Link LLVM libc++_static.a and libc++abi.a via the NDK clang sysroot
        // (only .a archives exist for both, so lld links them statically with
        // zero dependency on an unpackaged `libc++_shared.so`).
        println!("cargo:rustc-link-lib=c++_static");
        println!("cargo:rustc-link-lib=c++abi");
    }
}
