# Run deterministic audit regressions.
test-audit:
    vx cargo test --locked --lib audit

# Set STAGECUT_TEST_FFMPEG to an FFmpeg executable with libx264 and libvpx-vp9.
test-audit-codecs:
    vx cargo test --locked --lib audit::motion_tests::lossy_codecs_preserve_cadence_and_static_holds -- --ignored
