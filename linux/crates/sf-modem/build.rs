//! Builds the vendored ft8_lib (Sources/CFT8 in the repository, shared with the Mac app; see its
//! VENDORED.md) and SubFloor's small C interface to it, cft8.c.

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Sources/CFT8");
    let files = [
        "cft8.c",
        "common/monitor.c",
        "ft8/constants.c",
        "ft8/crc.c",
        "ft8/decode.c",
        "ft8/encode.c",
        "ft8/ldpc.c",
        "ft8/message.c",
        "ft8/text.c",
        "fft/kiss_fft.c",
        "fft/kiss_fftr.c",
    ];
    let mut build = cc::Build::new();
    build.include(&root).include(root.join("include")).opt_level(2).warnings(false);
    for f in files {
        build.file(root.join(f));
        println!("cargo:rerun-if-changed={}", root.join(f).display());
    }
    println!("cargo:rerun-if-changed={}", root.join("include/cft8.h").display());
    build.compile("cft8");
    println!("cargo:rustc-link-lib=m");
}
