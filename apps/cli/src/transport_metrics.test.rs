use super::{FrameClass, TransportMetrics, TransportSnapshot};

#[test]
fn counters_are_zero_before_anything_happens() {
    let m = TransportMetrics::default();
    assert_eq!(
        m.snapshot(),
        TransportSnapshot {
            route_calls: 0,
            route_errors: 0,
            error_payloads: 0,
            frames_seen: 0,
            frames_change: 0,
            frames_other: 0,
            frames_bad: 0,
            resyncs: 0,
            rounds: 0,
            timeouts: 0,
            by_route: vec![],
        }
    );
}

#[test]
fn route_errors_are_booked_to_the_route_that_failed() {
    let m = TransportMetrics::default();
    m.note_route_call("vdfs/root");
    m.note_route_call("vdfs/write");
    m.note_route_call("vdfs/write");
    m.note_route_error("vdfs/write");
    m.note_error_payload();

    let s = m.snapshot();
    assert_eq!((s.route_calls, s.route_errors, s.error_payloads), (3, 1, 1));
    assert_eq!(
        s.by_route,
        vec![
            ("vdfs/root".to_string(), 1, 0),
            ("vdfs/write".to_string(), 2, 1),
        ]
    );
}

#[test]
fn frame_classes_keep_seen_equal_to_the_sum_of_buckets() {
    let m = TransportMetrics::default();
    for class in [
        FrameClass::Change,
        FrameClass::Change,
        FrameClass::Resync,
        FrameClass::Other,
        FrameClass::Bad,
    ] {
        m.note_frame(class);
    }
    m.note_round();
    m.note_round();
    m.note_timeout();

    let s = m.snapshot();
    assert_eq!(
        s.frames_seen,
        s.frames_change + s.frames_other + s.frames_bad + s.resyncs
    );
    assert_eq!(
        (s.frames_change, s.frames_other, s.frames_bad, s.resyncs),
        (2, 1, 1, 1)
    );
    assert_eq!((s.rounds, s.timeouts), (2, 1));
}

#[test]
fn render_is_stable_and_separates_transport_errors_from_business_errors() {
    let m = TransportMetrics::default();
    m.note_route_call("vdfs/write");
    m.note_route_error("vdfs/write");
    m.note_error_payload();
    m.note_frame(FrameClass::Bad);
    m.note_timeout();

    let text = m.snapshot().render();
    assert!(text.starts_with("── 本机传输（进程内诊断，不涉及后端协议） ──\n"));
    assert!(text.contains("路由调用 1 / 传输错误 1 / 错误载荷 1\n"));
    assert!(text.contains("  vdfs/write：1 次（错误 1）\n"));
    assert!(text.contains("下行帧 1（变更 0 / 其他频道 0 / 坏帧 1）/ resync 0\n"));
    assert!(text.contains("轮次 0 / 等待超时 1\n"));
}
