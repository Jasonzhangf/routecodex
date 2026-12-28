import { createDirectNativeBinding } from './direct-native-binding.mjs';

// feature_id: sse.public_ts_lib_surface
// feature_id: sse.runtime_rust_dispatch
// canonical_builders: sse_public_ts_lib_surface_deleted_contract
// canonical_builders: build_sse_frames_from_json_json, build_json_from_sse_json
export const sse_public_ts_lib_surface_deleted_contract = true;

const { nativeFn, parseNativeRecord } = createDirectNativeBinding([
  'sharedmodule/llmswitch-core/dist/native/router_hotpath_napi.node',
]);

export async function collectSseBodyText(source) {
  const chunks = [];
  for await (const chunk of source) {
    chunks.push(typeof chunk === 'string' ? chunk : chunk.toString());
  }
  return chunks.join('');
}

export function buildJsonFromSseWithNative(input) {
  return parseNativeRecord(nativeFn('buildJsonFromSseJson')(JSON.stringify({
    protocol: input.protocol,
    body_text: input.bodyText,
    request_id: input.requestId,
    model: input.model,
    config: input.config ?? {},
  })), 'buildJsonFromSseJson');
}

export function buildSseFramesFromJsonWithNative(input) {
  const parsed = parseNativeRecord(nativeFn('buildSseFramesFromJsonJson')(JSON.stringify({
    protocol: input.protocol,
    response: input.response,
    request_id: input.requestId,
    model: input.model,
    config: input.config ?? {},
  })), 'buildSseFramesFromJsonJson');
  if (!Array.isArray(parsed.frames) || parsed.frames.some((frame) => typeof frame !== 'string')) {
    throw new Error('buildSseFramesFromJsonJson returned invalid frames');
  }
  return parsed;
}
