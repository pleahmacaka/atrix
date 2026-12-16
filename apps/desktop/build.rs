fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=atrix.rc");
    println!("cargo:rerun-if-changed=atrix.ico");
    embed_resource::compile("atrix.rc", embed_resource::NONE).manifest_optional()?;

    Ok(())
}
