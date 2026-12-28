import { createDirectNativeBinding } from './direct-native-binding.mjs';

const { nativeFn, parseNativeRecord } = createDirectNativeBinding([
  'sharedmodule/llmswitch-core/dist/native/router_hotpath_napi.node',
  'sharedmodule/llmswitch-core/rust-core/target/release/router_hotpath_napi.node',
  'sharedmodule/llmswitch-core/rust-core/target/debug/router_hotpath_napi.node',
]);

function stringifyArg(value) {
  return JSON.stringify(value ?? null);
}

export function buildResponsesPayloadFromChatNative(payload, context = {}) {
  return parseNativeRecord(
    nativeFn('buildResponsesPayloadFromChatJson')(
      stringifyArg(payload),
      stringifyArg(context),
    ),
    'buildResponsesPayloadFromChatJson',
  );
}

export function buildResponsesRequestFromChatNative(payload, context = {}, extras = {}) {
  const parsed = parseNativeRecord(
    nativeFn('buildResponsesRequestFromChatJson')(
      stringifyArg({ payload: payload ?? {}, context: context ?? null, extras: extras ?? null }),
    ),
    'buildResponsesRequestFromChatJson',
  );
  if (!parsed.request || typeof parsed.request !== 'object' || Array.isArray(parsed.request)) {
    throw new Error('buildResponsesRequestFromChatJson returned invalid request');
  }
  return parsed;
}

export function convertResponsesRequestToChatNative(payload, options = {}) {
  return parseNativeRecord(
    nativeFn('runResponsesOpenaiRequestCodecJson')(
      stringifyArg(payload ?? {}),
      stringifyArg(options ?? {}),
    ),
    'runResponsesOpenaiRequestCodecJson',
  );
}

export function captureReqInboundResponsesContextSnapshotJson(input) {
  return parseNativeRecord(
    nativeFn('captureReqInboundResponsesContextSnapshotJson')(
      stringifyArg(input ?? {}),
    ),
    'captureReqInboundResponsesContextSnapshotJson',
  );
}

export function normalizeAssistantTextToToolCallsJson(message, options = {}) {
  return parseNativeRecord(
    nativeFn('normalizeAssistantTextToToolCallsJson')(
      stringifyArg(message ?? {}),
      stringifyArg(options ?? {}),
    ),
    'normalizeAssistantTextToToolCallsJson',
  );
}

export function buildChatResponseFromResponsesDirectNative(payload) {
  return parseNativeRecord(
    nativeFn('buildChatResponseFromResponsesJson')(stringifyArg(payload)),
    'buildChatResponseFromResponsesJson',
  );
}
