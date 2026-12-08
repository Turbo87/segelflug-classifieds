use vergen_gitcl::{Emitter, Gitcl};

pub fn main() -> anyhow::Result<()> {
    let gitcl = Gitcl::builder().sha(true).build();
    Emitter::default().add_instructions(&gitcl)?.emit()?;
    Ok(())
}
