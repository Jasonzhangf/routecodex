use super::*;

fn collect_chunks(chunks: &[&[u8]]) -> Vec<Vec<u8>> {
    let mut splitter = SseFrameSplitter::new(SseTransportLimits::default());
    let mut frames = Vec::new();
    for chunk in chunks {
        frames.extend(
            splitter
                .push(Bytes::copy_from_slice(chunk))
                .expect("split chunk"),
        );
    }
    splitter.finish().expect("terminated stream");
    frames.into_iter().map(|frame| frame.to_vec()).collect()
}

#[test]
fn p5_ws1_sse_bytes_splitter_chunk_boundaries() {
    let input =
        b"event: one\r\ndata: {\"a\":1}\r\n\r\ndata: {\"b\":2}\n\n: comment\n\ndata: [DONE]\n\n";
    for split in 0..=input.len() {
        let frames = collect_chunks(&[&input[..split], &input[split..]]);
        assert_eq!(frames.len(), 4, "split={split}");
        assert_eq!(frames.concat(), input, "split={split}");
    }
}

#[test]
fn p5_ws1_sse_complete_frame_reuses_bytes_storage() {
    let input = Bytes::from_static(b"data: one\n\ndata: two\n\n");
    let mut splitter = SseFrameSplitter::new(SseTransportLimits::default());
    let frames = splitter.push(input.clone()).expect("split frames");
    assert_eq!(frames.len(), 2);
    let input_start = input.as_ptr() as usize;
    let input_end = input_start + input.len();
    for frame in &frames {
        let frame_start = frame.as_ptr() as usize;
        assert!(frame_start >= input_start && frame_start < input_end);
    }
}

#[test]
fn p5_ws1_sse_text_segments_preserve_trailing_incomplete_segment() {
    let input = "data: one\r\n\r\ndata: two";
    let segments = split_sse_text_segments(input).collect::<Vec<_>>();
    assert_eq!(segments, vec!["data: one\r\n\r\n", "data: two"]);
}
