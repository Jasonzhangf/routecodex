import { createDirectNativeBinding } from './direct-native-binding.mjs';

const { nativeFn, parseNativeRecord } = createDirectNativeBinding([
  'sharedmodule/llmswitch-core/dist/native/router_hotpath_napi.node',
]);

export function buildOpenAIChatFromAnthropicFull(payload, options = {}) {
  return parseNativeRecord(
    nativeFn('buildOpenaiChatFromAnthropicJson')(
      JSON.stringify(payload ?? {}),
      JSON.stringify(options ?? {}),
    ),
    'buildOpenaiChatFromAnthropicJson',
  );
}

export function buildOpenAIChatFromAnthropic(payload, options = {}) {
  const full = buildOpenAIChatFromAnthropicFull(payload, options);
  return full.request && typeof full.request === 'object' && !Array.isArray(full.request)
    ? full.request
    : {};
}

export function buildAnthropicRequestFromOpenAIChat(payload, options = {}) {
  return parseNativeRecord(
    nativeFn('buildAnthropicFromOpenaiChatJson')(
      JSON.stringify(payload ?? {}),
      JSON.stringify(options ?? {}),
    ),
    'buildAnthropicFromOpenaiChatJson',
  );
}

export const buildAnthropicFromOpenAIChat = buildAnthropicRequestFromOpenAIChat;

export function convertAnthropicRequest(payload, context = {}) {
  const full = buildOpenAIChatFromAnthropicFull(payload, { includeToolCallIds: true });
  const aliasMap = full.anthropicToolNameMap;
  if (aliasMap && typeof aliasMap === 'object' && !Array.isArray(aliasMap)) {
    context.metadata = context.metadata ?? {};
    context.metadata.anthropicToolNameMap = aliasMap;
  }
  return full.request && typeof full.request === 'object' && !Array.isArray(full.request)
    ? full.request
    : {};
}

export function convertAnthropicResponse(payload, context = {}) {
  const aliasMap =
    context.metadata && typeof context.metadata === 'object'
      ? context.metadata.anthropicToolNameMap
      : undefined;
  return buildAnthropicFromOpenAIChat(payload, {
    toolNameMap: aliasMap,
    requestId: context.requestId,
    entryEndpoint: context.entryEndpoint ?? context.endpoint,
  });
}

export function buildOpenAIChatFromAnthropicMessageResponse(payload) {
  const output = nativeFn('buildOpenaiChatResponseFromAnthropicMessageJson')(
    JSON.stringify(payload ?? {}),
    undefined,
  );
  return parseNativeRecord(output, 'buildOpenaiChatResponseFromAnthropicMessageJson');
}

export function buildAnthropicResponseFromChatResponse(chatResponse, options = {}) {
  const output = nativeFn('buildAnthropicResponseFromChatFullJson')(JSON.stringify({
    chat_response: JSON.stringify(chatResponse ?? {}),
    alias_map: options?.aliasMap ? JSON.stringify(options.aliasMap) : undefined,
  }));
  const parsed = parseNativeRecord(output, 'buildAnthropicResponseFromChatFullJson');
  return JSON.parse(parsed.result);
}
