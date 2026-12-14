import Foundation
import CAppSDK

public enum TableEngine {
    public enum Failure: Error {
        case rejected(String)
        case bridge(String)
    }

    public static func decideJSON(_ request: String) throws -> String {
        let reply = request.utf8CString.withUnsafeBytes { bytes in
            appsdk_v1_decide_json(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count - 1)
        }
        defer { appsdk_v1_release(reply) }
        let buffer = UnsafeBufferPointer(start: reply.bytes, count: reply.len)
        guard let text = String(bytes: buffer, encoding: .utf8) else {
            throw Failure.bridge("INVALID_REPLY_UTF8")
        }
        switch reply.status {
        case 0: return text
        case 1: throw Failure.rejected(text)
        default: throw Failure.bridge(text)
        }
    }
}
