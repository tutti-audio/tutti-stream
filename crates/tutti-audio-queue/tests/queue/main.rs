//! The two readers of a queue: the frames of the exact one, the following one against analytic
//! figures, which written frame each says it gave, what is refused, and reads of other lengths
//! than prepared.

mod controller;
mod exact;
mod follow;
mod long;
mod position;
mod prepare;
mod rhythm;
mod support;
mod threads;

#[global_allocator]
static ALLOCATOR: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
