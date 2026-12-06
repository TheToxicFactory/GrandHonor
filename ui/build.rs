#[path = "../tools/release/resource.rs"]
mod resource;

fn main() {
    println!("cargo:rerun-if-changed=grandhonor.rc");
    println!("cargo:rerun-if-changed=../Assets/GrandHonor.ico");
    resource::compile(false);
}
