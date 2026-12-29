//! Runtime-owned SSE object boundary.
//!
//! `routecodex-v3-sse` owns bytes, fields, frame boundaries, limits, and
//! transport errors only. This module is the adjacent runtime boundary where
//! provider `data` text becomes an object and where typed protocol consumers
//! may notify or rewrite business content.

use routecodex_v3_sse::{
    build_sse_transport_in_02_from_fields, build_sse_transport_in_03_from_sse_transport_in_02,
    build_sse_transport_out_04_from_sse_transport_in_03, SseField,
    SseTransportIn03ValidatedFrameStream, SseTransportOut04EncodedChunk,
};
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq)]
pub struct SseObjectFrame {
    event_name: Option<String>,
    data_value: Option<Value>,
    data_present: bool,
    done: bool,
    json_valid: bool,
}

impl SseObjectFrame {
    pub fn from_json(data_json: impl Into<String>) -> Result<Self, SseObjectError> {
        let data_json = data_json.into();
        let data_value = serde_json::from_str::<Value>(&data_json).map_err(|error| {
            SseObjectError::InvalidJson {
                message: error.to_string(),
            }
        })?;
        Ok(Self {
            event_name: None,
            data_value: Some(data_value),
            data_present: true,
            done: false,
            json_valid: true,
        })
    }

    pub fn from_event_json(
        event_name: Option<String>,
        data_json: impl Into<String>,
    ) -> Result<Self, SseObjectError> {
        let mut object = Self::from_json(data_json)?;
        object.event_name = event_name;
        Ok(object)
    }

    pub fn from_frame(frame: &SseTransportIn03ValidatedFrameStream) -> Self {
        let mut event_name = None;
        let mut single_data: Option<&str> = None;
        let mut data_lines: Option<Vec<String>> = None;
        for field in frame.frame().fields() {
            if let SseField::Named { name, value } = field {
                match name.as_str() {
                    "event" => event_name = Some(value.clone()),
                    "data" => {
                        if let Some(lines) = data_lines.as_mut() {
                            lines.push(value.clone());
                        } else if let Some(first) = single_data.take() {
                            let mut lines = Vec::with_capacity(2);
                            lines.push(first.to_owned());
                            lines.push(value.clone());
                            data_lines = Some(lines);
                        } else {
                            single_data = Some(value.as_str());
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(single) = single_data {
            let done = single.trim() == "[DONE]";
            let data_value = (!done)
                .then(|| serde_json::from_str::<Value>(single).ok())
                .flatten();
            let json_valid = done || data_value.is_some();
            return Self {
                event_name,
                data_value,
                data_present: true,
                done,
                json_valid,
            };
        }
        if let Some(lines) = data_lines {
            let data_text = lines.join("\n");
            let done = data_text.trim() == "[DONE]";
            let data_value = (!done)
                .then(|| serde_json::from_str::<Value>(&data_text).ok())
                .flatten();
            let json_valid = done || data_value.is_some();
            return Self {
                event_name,
                data_value,
                data_present: true,
                done,
                json_valid,
            };
        }
        Self {
            event_name,
            data_value: None,
            data_present: false,
            done: false,
            json_valid: true,
        }
    }

    pub fn event_name(&self) -> Option<&str> {
        self.event_name.as_deref()
    }

    pub fn normalized_data_json(&self) -> Option<String> {
        self.data_value
            .as_ref()
            .and_then(|value| serde_json::to_string(value).ok())
    }

    pub fn data_value(&self) -> Option<&Value> {
        self.data_value.as_ref()
    }

    /// Move the parsed object out so a consumer can reuse its allocation
    /// instead of cloning the whole JSON tree. Consumers must either pass the
    /// value back through `replace_data_value` or return `RewriteData`.
    pub fn take_data_value(&mut self) -> Option<Value> {
        self.data_value.take()
    }

    pub fn has_data(&self) -> bool {
        self.data_present
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn is_json_valid(&self) -> bool {
        self.json_valid
    }

    pub fn replace_data_value(&mut self, data_value: Value) {
        self.data_value = Some(data_value);
        self.data_present = true;
        self.done = false;
        self.json_valid = true;
    }

    pub fn encode_sse(&self) -> Result<Vec<u8>, SseObjectError> {
        let mut fields = Vec::new();
        if let Some(event_name) = &self.event_name {
            fields.push(SseField::Named {
                name: "event".to_owned(),
                value: event_name.clone(),
            });
        }
        if let Some(data_json) = self.normalized_data_json() {
            fields.push(SseField::Named {
                name: "data".to_owned(),
                value: data_json,
            });
        }
        let decoded = build_sse_transport_in_02_from_fields(fields)
            .and_then(build_sse_transport_in_03_from_sse_transport_in_02)
            .map_err(|error| SseObjectError::Consumer {
                message: error.to_string(),
            })?;
        Ok(build_sse_transport_out_04_from_sse_transport_in_03(&decoded).into_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SseObjectError {
    #[error("SSE object data is not valid JSON: {message}")]
    InvalidJson { message: String },
    #[error("SSE object consumer failed: {message}")]
    Consumer { message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SseObjectConsumerAction {
    Pass,
    RewriteData,
}

pub trait SseObjectConsumer {
    fn consume(
        &mut self,
        object: &mut SseObjectFrame,
    ) -> Result<SseObjectConsumerAction, SseObjectError>;
}

pub fn process_sse_object_frame_shared<C: SseObjectConsumer>(
    frame: &SseTransportIn03ValidatedFrameStream,
    consumer: &mut C,
) -> Result<bytes::Bytes, SseObjectError> {
    process_sse_object_frame_inner(frame, consumer).map(|chunk| chunk.into_shared_bytes())
}

fn process_sse_object_frame_inner<C: SseObjectConsumer>(
    frame: &SseTransportIn03ValidatedFrameStream,
    consumer: &mut C,
) -> Result<SseTransportOut04EncodedChunk, SseObjectError> {
    let original_event_name = frame.frame().fields().iter().find_map(|field| match field {
        SseField::Named { name, value } if name == "event" => Some(value.as_str()),
        _ => None,
    });
    let mut object = SseObjectFrame::from_frame(frame);
    let action = consumer.consume(&mut object)?;
    if object.event_name() != original_event_name {
        return Err(SseObjectError::Consumer {
            message: "consumer changed the event name".to_owned(),
        });
    }
    if matches!(action, SseObjectConsumerAction::Pass) {
        if let Some(raw) = frame.frame().raw_bytes_shared() {
            return Ok(SseTransportOut04EncodedChunk::from_shared_bytes(raw));
        }
        return Ok(build_sse_transport_out_04_from_sse_transport_in_03(frame));
    }
    let mut fields = Vec::new();
    let mut emitted_data = false;
    for field in frame.frame().fields() {
        match field {
            SseField::Named { name, .. } if name == "data" => {
                if !emitted_data {
                    emitted_data = true;
                    if let Some(data_json) = object.normalized_data_json() {
                        fields.push(SseField::Named {
                            name: "data".to_owned(),
                            value: data_json,
                        });
                    }
                }
            }
            other => fields.push(other.clone()),
        }
    }
    let rewritten = build_sse_transport_in_02_from_fields(fields)
        .and_then(build_sse_transport_in_03_from_sse_transport_in_02)
        .map_err(|error| SseObjectError::Consumer {
            message: error.to_string(),
        })?;
    Ok(build_sse_transport_out_04_from_sse_transport_in_03(
        &rewritten,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_sse::{
        build_v3_sse_transport_in_01_raw_chunk, SseIncrementalDecoder, SseTransportLimits,
    };

    struct RewriteGenericObject;

    impl SseObjectConsumer for RewriteGenericObject {
        fn consume(
            &mut self,
            object: &mut SseObjectFrame,
        ) -> Result<SseObjectConsumerAction, SseObjectError> {
            let mut value = object.data_value().cloned().unwrap_or(Value::Null);
            value["rewritten"] = Value::Bool(true);
            object.replace_data_value(value);
            Ok(SseObjectConsumerAction::RewriteData)
        }
    }

    fn generic_frame() -> SseTransportIn03ValidatedFrameStream {
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        decoder
            .push(build_v3_sse_transport_in_01_raw_chunk(
                b"event: generic\ndata: {\"kind\":\"value\"}\n\n",
            ))
            .unwrap()
            .pop()
            .unwrap()
    }

    #[test]
    fn runtime_object_consumer_rewrites_data_without_changing_transport_event() {
        let output =
            process_sse_object_frame_shared(&generic_frame(), &mut RewriteGenericObject).unwrap();
        let text = String::from_utf8(output.to_vec()).unwrap();
        assert!(text.contains("event: generic"));
        assert!(text.contains("\"rewritten\":true"));
    }

    #[test]
    fn runtime_object_consumer_rejects_event_name_rewrite() {
        struct RewriteEvent;
        impl SseObjectConsumer for RewriteEvent {
            fn consume(
                &mut self,
                object: &mut SseObjectFrame,
            ) -> Result<SseObjectConsumerAction, SseObjectError> {
                object.event_name = Some("forbidden".to_owned());
                Ok(SseObjectConsumerAction::Pass)
            }
        }
        let error =
            process_sse_object_frame_shared(&generic_frame(), &mut RewriteEvent).unwrap_err();
        assert!(error.to_string().contains("changed the event name"));
    }

    #[test]
    fn multiline_data_frame_folds_into_single_data_line_on_rewrite() {
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let frame = decoder
            .push(build_v3_sse_transport_in_01_raw_chunk(
                b"event: generic\ndata: {\"kind\":\ndata: \"value\"}\n\n",
            ))
            .unwrap()
            .pop()
            .unwrap();
        let output = process_sse_object_frame_shared(&frame, &mut RewriteGenericObject).unwrap();
        let text = String::from_utf8(output.to_vec()).unwrap();
        assert_eq!(
            text.matches("data:").count(),
            1,
            "multi-line data: must fold into a single data: line on rewrite, got: {text}"
        );
        assert!(text.contains("\"rewritten\":true"));
    }

    #[test]
    fn from_frame_parses_multiline_data_json_without_dropping_tail_lines() {
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let frame = decoder
            .push(build_v3_sse_transport_in_01_raw_chunk(
                b"event: generic\ndata: {\"kind\":\ndata: \"value\",\"count\":2}\n\n",
            ))
            .unwrap()
            .pop()
            .unwrap();
        let object = SseObjectFrame::from_frame(&frame);
        assert!(object.has_data());
        assert!(object.is_json_valid());
        assert_eq!(
            object.data_value(),
            Some(&serde_json::json!({"kind": "value", "count": 2}))
        );
    }
}
