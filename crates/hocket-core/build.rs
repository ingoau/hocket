fn main() {
    println!("cargo:rerun-if-changed=src/automix/signalsmith/shim.cpp");
    println!("cargo:rerun-if-changed=src/automix/signalsmith/signalsmith-stretch.h");
    println!("cargo:rerun-if-changed=src/automix/signalsmith/signalsmith-linear/stft.h");
    println!("cargo:rerun-if-changed=src/automix/signalsmith/signalsmith-linear/fft.h");

    if std::env::var_os("CARGO_FEATURE_SIGNALSMITH_STRETCH").is_none() {
        return;
    }

    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++14")
        .file("src/automix/signalsmith/shim.cpp")
        .include("src/automix/signalsmith")
        // Signalsmith Stretch is ~10x slower unoptimised; optimise even in debug/test builds.
        .opt_level(3)
        .warnings(false);

    if !build.get_compiler().is_like_msvc() {
        build.flag("-fno-exceptions").flag("-fno-rtti");
    }

    let is_android = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android");
    if is_android {
        // Default on Android is c++_shared, which fails to load unless libc++_shared.so is
        // packaged in the APK. Link the static runtime into libhocket_android.so instead.
        build.cpp_link_stdlib("c++_static");
    }

    build.compile("hocket_signalsmith_stretch");

    if is_android {
        // In Android NDK LLVM, operator new/delete live in libc++abi.a alongside libc++_static.a.
        // Emit it after the compiled archive and c++_static so lld resolves all C++ symbols.
        println!("cargo:rustc-link-lib=c++abi");
    }
}
