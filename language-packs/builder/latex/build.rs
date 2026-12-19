fn main() {
    println!("cargo:rerun-if-changed=c_src/scanner.c");
    cc::Build::new()
        .std("c11")
        .include("c_src")
        .file("c_src/scanner.c")
        .compile("tree_sitter_latex_scanner");
}
