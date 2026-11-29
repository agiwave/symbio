use super::{bus_frame_of, Frame};
use crate::transport_metrics::TransportMetrics;
use serde_json::{json, Value};
use symbio_platform::kernel::plugin::PluginFrame;
use symbio_plugin_api::{event_bus_build_envelope, EVENT_BUS_KIND_SYSTEM, EVENT_BUS_KIND_VDFS};

fn frame(kind: &str, data: Value) -> PluginFrame {
    PluginFrame::data(event_bus_build_envelope(kind, None, data))
}

#[test]
fn vdfs_change_is_booked_as_change_not_bad() {
    let metrics = TransportMetrics::default();
    let got = bus_frame_of(
        frame(
            EVENT_BUS_KIND_VDFS,
            json!({ "path": "root/session/s1", "data": null }),
        ),
        &metrics,
    );
    assert!(matches!(got, Some(Frame::Change(_))));
    let s = metrics.snapshot();
    assert_eq!(
        (s.frames_seen, s.frames_change, s.frames_bad, s.resyncs),
        (1, 1, 0, 0)
    );
}

#[test]
fn resync_marker_is_booked_once_at_the_ingress() {
    let metrics = TransportMetrics::default();
    let got = bus_frame_of(
        frame(EVENT_BUS_KIND_VDFS, json!({ "type": "resync" })),
        &metrics,
    );
    assert!(matches!(got, Some(Frame::Resync)));
    let s = metrics.snapshot();
    assert_eq!((s.frames_seen, s.resyncs, s.frames_bad), (1, 1, 0));
}

#[test]
fn other_channel_frames_are_expected_loss_not_bad_frames() {
    let metrics = TransportMetrics::default();
    let got = bus_frame_of(
        frame(EVENT_BUS_KIND_SYSTEM, json!({ "path": "elsewhere" })),
        &metrics,
    );
    assert!(got.is_none());
    let s = metrics.snapshot();
    assert_eq!((s.frames_seen, s.frames_other, s.frames_bad), (1, 1, 0));
}

#[test]
fn vdfs_envelope_with_unknown_payload_is_a_bad_frame() {
    let metrics = TransportMetrics::default();
    let got = bus_frame_of(
        frame(EVENT_BUS_KIND_VDFS, json!({ "type": "unknown" })),
        &metrics,
    );
    assert!(got.is_none());
    let s = metrics.snapshot();
    assert_eq!((s.frames_seen, s.frames_bad, s.frames_other), (1, 1, 0));
}

#[test]
fn non_data_frame_is_not_mistaken_for_a_bad_vdfs_frame() {
    let metrics = TransportMetrics::default();
    let got = bus_frame_of(PluginFrame::Error("boom".to_string(), None), &metrics);
    assert!(got.is_none());
    assert_eq!(metrics.snapshot().frames_other, 1);
}
