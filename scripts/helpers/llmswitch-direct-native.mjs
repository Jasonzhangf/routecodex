import { createDirectNativeBinding } from './direct-native-binding.mjs';

const { nativeFn, parseNativeRecord } = createDirectNativeBinding([
  'sharedmodule/llmswitch-core/rust-core/target/release/router_hotpath_napi.node',
  'sharedmodule/llmswitch-core/rust-core/target/debug/router_hotpath_napi.node',
  'sharedmodule/llmswitch-core/dist/native/router_hotpath_napi.node',
]);

export function executeResponsesStoreOperationEnvelope(operation, payload = {}) {
  return parseNativeRecord(
    nativeFn('executeResponsesConversationStoreOperationJson')(
      JSON.stringify({
        operation,
        payload,
        persistenceFilePath: process.env.ROUTECODEX_RESPONSES_CONVERSATION_STORE,
      }),
    ),
    'executeResponsesConversationStoreOperationJson',
  );
}

function executeResponsesStoreOperation(operation, payload = {}) {
  const parsed = executeResponsesStoreOperationEnvelope(operation, payload);
  if (parsed.ok === false) {
    const error = parsed.error && typeof parsed.error === 'object' ? parsed.error : {};
    throw new Error(String(error.message ?? `${operation} responses store operation failed`));
  }
  if (parsed.ok !== true) {
    throw new Error('executeResponsesConversationStoreOperationJson returned invalid envelope');
  }
  return parsed.result;
}

export function getHubPipelineVirtualRouterStatusNative(handle) {
  if (typeof handle !== 'string' || handle.length === 0) {
    throw new Error('getHubPipelineVirtualRouterStatusNative requires non-empty handle');
  }
  return parseNativeRecord(
    nativeFn('hubPipelineVirtualRouterStatusJson')(handle),
    'hubPipelineVirtualRouterStatusJson',
  );
}

export function captureResponsesRequestContextForRequest(args) {
  executeResponsesStoreOperation('capture_request_context', args);
}

export function recordResponsesResponseForRequest(args) {
  executeResponsesStoreOperation('record_response', args);
}

export function getResponsesConversationStoreDebugStats() {
  return executeResponsesStoreOperation('debug_stats');
}
