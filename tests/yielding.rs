//! H9 (g), format 4: a field write that yields to what its writer had not seen (tag 15,
//! `set_field_yielding`), and the void rule (a yielding write below its writer's last in the
//! register is void, by the strict Lamport comparison): crafted cases, the clock at its cap, an
//! abandoned transaction, random sessions, and the cost of a register with void writes (ignored).
#![allow(clippy::type_complexity)]

#[path = "yielding/abort.rs"]
mod abort;
#[path = "yielding/cap.rs"]
mod cap;
#[path = "yielding/cost_void.rs"]
mod cost_void;
#[path = "yielding/craft.rs"]
mod craft;
#[path = "yielding/crafted.rs"]
mod crafted;
#[path = "yielding/random.rs"]
mod random;
