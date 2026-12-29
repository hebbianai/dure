/// What an entry delivers: a remote agent's message, a child Run's result,
/// or a message this computer relays to an agent on another backend. Each
/// kind has its own budgets and holds per recipient, and its IDs end with a
/// mark of their own, so what one kind has waiting never counts against
/// another.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Kind {
    Message,
    ChildResult,
    Relay,
}
