//! `Sink`: everything the own agent loop reports while it runs and asks of its host. The
//! loop runs in an `explorer agent` process, whose sink writes the events its parent
//! turn applies to the node.

use std::future::Future;
use std::pin::Pin;

/// What a run of `agent_loop::run` reports and asks of whoever hosts it.
pub trait Sink: Send {
    /// The messages that joined since the last round: user input and Explorer's notes.
    fn injected(&mut self)
    -> Pin<Box<dyn Future<Output = Vec<crate::agent::Message>> + Send + '_>>;

    /// The last answer called no tool: whether the run goes on, with what joined it waiting.
    fn settle(&mut self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;

    /// Something the run did: a message, a streamed chunk, a tool call starting.
    fn report(&mut self, report: crate::agent::wire::Report);
}
