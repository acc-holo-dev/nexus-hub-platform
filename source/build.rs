fn main() {
    println!("cargo:rerun-if-changed=server/migrations");
    println!("cargo:rerun-if-changed=web/templates");
}
