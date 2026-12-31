fn main() {
    // Изменение SQL и шаблонов должно пересобрать встроенные ресурсы.
    println!("cargo:rerun-if-changed=database/schema.sql");
    println!("cargo:rerun-if-changed=web");
    println!("cargo:rerun-if-changed=askama.toml");
}
