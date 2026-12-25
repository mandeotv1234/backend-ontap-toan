// Thêm file migration mới thì phải biên dịch lại để file được nhúng vào chương trình.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
