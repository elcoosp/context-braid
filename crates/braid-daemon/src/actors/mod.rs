//! Supervised actors (M10, `docs/milestones/M10.md`): the daemon core is a
//! small set of supervised actors on Tokio — the registry actor (session/tab/
//! policy state), the effects executor (I/O adapter) and the watchdog
//! heartbeat — communicating by typed channels, restartable with backoff and
//! health reporting.

pub mod daemon;
pub mod daemon_audit;
pub mod daemon_focus;
pub mod daemon_start;
pub mod durable_handle;
pub mod effects;
pub mod registry;
pub mod registry_asp;
// M96 slice 3: the config-document helpers (the mechanical M1 A3 split).
pub mod registry_ci_loop;
pub mod registry_config;
pub mod registry_handle;
pub mod registry_learning;
pub mod registry_msg;
pub mod registry_projects;
// M97: the config family's pure-read arms (the mechanical M1 A3 split).
pub mod registry_reads;
pub mod registry_sessions;
pub mod registry_shell;
pub mod supervisor;

pub use daemon::{ActorSet, Daemon, RegistryHandle};
pub use effects::Effect;
pub use registry::{ConfigView, RegistryMsg, TabSyncOutcome};
pub use supervisor::{ActorHealth, RestartPolicy, SupervisedActor, spawn_supervised};
