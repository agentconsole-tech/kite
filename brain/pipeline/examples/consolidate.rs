//! Runs the memory pipeline against the installed agent CLI (Claude Code,
//! via `llm::AgentClient`), so you can actually see extraction +
//! reconciliation happen instead of taking it on faith. Uses `memory`'s
//! in-memory stores and `llm`'s agent client — nothing here is about the storage decision, that's for later.
//! This file is a good illustration of the three-crate split: it's the
//! only place that imports from `memory`, `llm`, AND `pipeline` at once.
//!
//! Needs an agent CLI installed and signed in (e.g. `claude`).
//!
//! Then: cargo run -p pipeline --example consolidate

use llm::AgentClient;
use memory::{
    EpisodicStore, Episode, EpisodeRole, InMemoryEpisodicStore, InMemoryProceduralStore,
    InMemorySemanticStore, ProceduralStore, SemanticStore,
};
use pipeline::MemoryPipeline;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let episodic = InMemoryEpisodicStore::new();
    let semantic = InMemorySemanticStore::new();
    let procedural = InMemoryProceduralStore::new();
    let llm = AgentClient::detect(None).expect("no agent CLI found — install and sign in to Claude Code");

    // --- round 1: a normal study session -----------------------------
    println!("== round 1: seeding a conversation ==");
    for (role, text) in [
        (EpisodeRole::User, "I'm trying to understand Redis replication today."),
        (EpisodeRole::Assistant, "Sure — what part is tripping you up?"),
        (EpisodeRole::User, "Quorum reads mostly. Also, for context, I use Postgres as my main database at work."),
        (EpisodeRole::Assistant, "Got it. On quorum reads: a replica can lag the primary, so a read from a lagging replica can return stale data."),
        (EpisodeRole::User, "That makes sense. I usually study in 45 minute blocks with a 10 minute break, so let's wrap this block up here."),
    ] {
        episodic.append(Episode::new(role, text)).await?;
    }

    let pipeline = MemoryPipeline::new(&episodic, &semantic, &procedural, &llm);
    println!("running consolidation (this calls the local model, give it a bit)...");
    let report = pipeline.run_once().await?;
    println!("{report:#?}\n");

    print_state(&semantic, &procedural).await?;

    // --- round 2: things change - db migrated to a new team ----------
    println!("\n== round 2: a fact evolves ==");
    for (role, text) in [
        (EpisodeRole::User, "Update: since switching teams last month, we've moved off Postgres onto Redis as the primary store."),
        (EpisodeRole::Assistant, "Noted — that's a pretty different operational model, happy to help with the transition."),
    ] {
        episodic.append(Episode::new(role, text)).await?;
    }

    println!("running consolidation again...");
    let report = pipeline.run_once().await?;
    println!("{report:#?}\n");

    print_state(&semantic, &procedural).await?;

    // --- show the interference handling in action ---------------------
    println!("\n== retrieval: current vs historical ==");
    let current = semantic.search("what database does the user use", true).await?;
    println!("current-state query (active only) -> {:?}", current.iter().map(|f| &f.value).collect::<Vec<_>>());

    let historical = semantic.search("database", false).await?;
    println!("historical query (active + superseded) -> {:?}", historical.iter().map(|f| (&f.value, &f.status)).collect::<Vec<_>>());

    Ok(())
}

async fn print_state(semantic: &InMemorySemanticStore, procedural: &InMemoryProceduralStore) -> anyhow::Result<()> {
    println!("-- semantic facts --");
    for f in semantic.all().await? {
        println!(
            "  [{:?}] {} {} = {:?} (context: {:?}, strength: {:.2})",
            f.status, f.subject, f.predicate, f.value, f.context, f.decay.strength_now()
        );
    }
    println!("-- procedural patterns --");
    for p in procedural.all().await? {
        println!("  {} (observed {}x, strength: {:.2})", p.description, p.observations, p.decay.strength_now());
    }
    Ok(())
}
