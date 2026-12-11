fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    embed_resource::compile_for(
        "assets/app.rc",
        ["ytm-revamped-sign-in"],
        embed_resource::NONE,
    )
    .manifest_required()
    .expect("application icon resource compilation failed");
}
