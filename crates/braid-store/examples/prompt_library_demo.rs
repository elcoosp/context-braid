//! The M149 prompt-library demo (`docs/milestones/M149.md`): initialize
//! the starter library in a temp folder, search it, render a prompt with
//! the five plan variables (A1: resolved or clearly flagged), mirror the
//! scan into the store index (T1) and exercise the A2 refresh seam.
//!
//! Run: `cargo run -p braid-store --example prompt_library_demo`

use braid_store::prompt_library::{
    PromptVars, default_prompts_dir, fingerprint_folder, init_folder, refresh_if_changed, render,
    scan_library, search,
};
use braid_store::store::BraidStore;
use braid_store::{SqliteStore, StoredPromptIndex};

fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let library = dir.path().join("prompts");

    // T3: the starter library lands in a fresh folder.
    let written = init_folder(&library)?;
    println!(
        "initialized {written} starter file(s) in {}",
        library.display()
    );

    // T1: the scan reads the Markdown + frontmatter documents.
    let scan = scan_library(&library)?;
    println!("scanned {} document(s)", scan.documents.len());
    for document in &scan.documents {
        println!(
            "  {}\t{}\t{}",
            document.frontmatter.name,
            document.frontmatter.scope.as_str(),
            document.frontmatter.description,
        );
    }

    // T2: the search ranks a name hit above a body hit.
    let hits = search(&scan.documents, "review");
    println!("search `review` → {} hit(s):", hits.len());
    for hit in &hits {
        println!("  {}", hit.frontmatter.name);
    }

    // A1: the render resolves or clearly flags every placeholder.
    let review = scan
        .documents
        .iter()
        .find(|document| document.frontmatter.name == "code-review")
        .ok_or_else(|| anyhow::anyhow!("the code-review starter is missing"))?;
    let vars = PromptVars {
        repo: Some("acme/widgets".to_string()),
        branch: Some("copilot/fix-42".to_string()),
        diff: Some("-old\n+new\n".to_string()),
        failing_tests: None,
        selection: None,
    };
    let out = render(review, &vars);
    println!(
        "render code-review → {} (missing: {:?})",
        match out.resolution {
            braid_store::prompt_library::VariableResolution::Complete => "complete",
            braid_store::prompt_library::VariableResolution::Partial => "partial",
        },
        out.missing
    );
    println!("--- rendered prompt ---");
    println!("{}", out.text);

    // T1: the store index mirrors the folder.
    let db_dir = dir.path().join("db");
    let (store, _notice) = SqliteStore::open(&db_dir.join("braid.db"))?;
    let rows: Vec<StoredPromptIndex> = scan
        .documents
        .iter()
        .map(|document| StoredPromptIndex::of(document, 1_760_000_000_000))
        .collect();
    let live = store.sync_prompt_index(&rows)?;
    println!("store index: {live} prompt(s)");

    // A2: the refresh seam picks up an external edit on the next poll
    // tick (500 ms, inside the 1 s budget) — here the edit is immediate.
    let mut last = Some(
        fingerprint_folder(&library)?
            .ok_or_else(|| anyhow::anyhow!("the library folder vanished"))?,
    );
    let quiet = refresh_if_changed(&library, &mut last)?;
    println!("refresh with no edit → churn: {}", quiet.is_some());
    std::fs::write(
        library.join("note.md"),
        "---\nname: note\ndescription: An external edit\nscope: global\n---\nHello {{repo}}.\n",
    )?;
    let next = refresh_if_changed(&library, &mut last)?;
    println!(
        "refresh after an external edit → churn: {}, documents: {}",
        next.is_some(),
        next.map_or(0, |scan| scan.documents.len()),
    );

    // The default folder lives in the private run dir (INV-10).
    println!(
        "default library folder (unused here): {}",
        default_prompts_dir().display()
    );
    Ok(())
}
