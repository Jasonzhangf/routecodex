import AppSDKTableEngine
import Dispatch

let request = #"{"facts":{"id":1},"rules":[{"when":{"id":1},"plan":["你好",1e30]}]}"#
let changed = #"{"facts":{"id":1},"rules":[{"when":{"id":1},"plan":false}]}"#
let hit = try TableEngine.decideJSON(request)
let second = try TableEngine.decideJSON(changed)
precondition(hit == #"["你好",1e30]"# && second == "false")
print(hit, second)
var effects = [String]()
for (input, code) in [
    (request + "\0", "TABLE_INVALID_REQUEST"),
    (#"{"facts":{},"rules":[]}"#, "TABLE_NO_MATCH"),
    (#"{"facts":{},"rules":[{"when":{},"plan":1},{"when":{},"plan":2}]}"#, "TABLE_RULE_AMBIGUOUS"),
    (#"{"mode":"all","facts":{},"rules":[{"when":{},"plan":1},{"when":{},"require":{"ok":true},"plan":2}]}"#, "TABLE_GUARD_DENIED")
] {
    do {
        effects.append(try TableEngine.decideJSON(input))
        fatalError("unexpected success")
    } catch TableEngine.Failure.rejected(let actual) {
        precondition(actual == code && effects.isEmpty)
        print(actual, "effects", effects.count)
    }
}
DispatchQueue.concurrentPerform(iterations: 100) { _ in
    let result = try! TableEngine.decideJSON(request)
    precondition(result == hit)
}
