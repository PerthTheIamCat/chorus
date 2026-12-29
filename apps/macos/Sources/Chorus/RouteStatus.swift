import Foundation

/// What the Auto router is doing: a spinner in the model chip while it thinks,
/// and the reason for its choice when the person points at the chip.
enum RouteStatus: Equatable {
    case thinking(routerModel: String, candidates: Int)
    case chosen(agent: String, model: String, effort: String, preset: String, reason: String)
}
