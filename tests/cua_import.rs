use serde_json::json;
use sha2::{Digest, Sha256};
use stagecut::capture::import_showcase;
use stagecut::media::{available_video_formats, render_screenplay};
use stagecut::model::CompiledStory;
use stagecut::screenplay::{load_screenplay, Screenplay};

#[test]
fn reject_partial_discontinuous_or_inconsistent_manifests_before_decoding() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("showcase.manifest.json");
    let dest = dir.path().join("cut.json");
    let base = json!({"active":false,"finalized":true,"width":160,"height":90,"fps":10,
        "duration_ms":500,"frames":5,"current_partial":null,"segments":[
        {"index":0,"path":"showcase.mp4","start_ms":0,"duration_ms":500,"width":160,"height":90,"fps":10,"frames":5,"finalized":true}
    ]});
    for (key, value) in [
        ("/active", json!(true)),
        ("/finalized", json!(false)),
        ("/frames", json!(7)),
        ("/segments/0/start_ms", json!(3)),
        ("/segments/0/finalized", json!(false)),
        ("/segments/0/index", json!(1)),
        ("/current_partial", json!("still.partial.mp4")),
        ("/segments/0/path", json!("showcase.partial.mp4")),
    ] {
        let mut bad = base.clone();
        *bad.pointer_mut(key).unwrap() = value;
        std::fs::write(&source, bad.to_string()).unwrap();
        let error = import_showcase(&source, Some(&dest)).unwrap_err();
        assert!(
            !error.to_string().contains("Missing or non-local"),
            "{key}: {error}"
        );
        assert!(!dest.exists());
    }
}

#[test]
fn verify_each_decoded_sample_pause_and_digest_before_writing() {
    if !available_video_formats().is_ok_and(|formats| formats.contains(&"mp4")) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let temp = dir.path();
    let manifest = temp.join("showcase.manifest.json");
    let out = temp.join("nested").join("result.json");
    let raw = temp.join("showcase.mp4");
    let mapping = temp.join("showcase.capture.jsonl");
    image::RgbaImage::from_pixel(160, 90, image::Rgba([15, 40, 80, 255]))
        .save(temp.join("sample.png"))
        .unwrap();
    let sp: Screenplay = serde_json::from_value(json!({"version":1,
        "edit":{"scenes":[{"kind":"image","path":"sample.png","duration_ms":400}]},
        "render":{"width":160,"height":90,"fps":10}
    }))
    .unwrap();
    let story = CompiledStory::compile_auto(&sp, &temp.join("demo.json")).unwrap();
    let report = render_screenplay(&story, &raw).unwrap();
    assert_eq!(report.frames, 5);
    std::fs::copy(&raw, temp.join("showcase-0002.mp4")).unwrap();
    let schema = "dcc-cua-recorded-frame-v1";
    let mut lines = String::new();
    for i in 0..10 {
        if i == 5 {
            lines.push_str(&json!({"schema":schema,"kind":"pause","media_end_ms":500,"next_media_sample_index":5}).to_string());
            lines.push('\n');
        }
        lines.push_str(
            &json!({"schema":schema,"kind":"frame","media_sample_index":i,
            "segment_index":i/5,"media_start_ms":i*100,"encoded_width":160,"encoded_height":90})
            .to_string(),
        );
        lines.push('\n');
    }
    std::fs::write(&mapping, &lines).unwrap();
    let mut doc = json!({"active":false,"finalized":true,"width":160,"height":90,"fps":10,
        "duration_ms":1000,"frames":10,"current_partial":null,"segments":[
        {"index":0,"path":"relocated/showcase.mp4","start_ms":0,"duration_ms":500,"width":160,"height":90,"fps":10,"frames":5,"finalized":true},
        {"index":1,"path":"showcase-0002.mp4","start_ms":500,"duration_ms":500,"width":160,"height":90,"fps":10,"frames":5,"finalized":true}
    ],"capture_provenance":{"schema":schema,"path":"showcase.capture.jsonl",
         "finalized":true,"frames":10,"records":11,"sha256":format!("{:x}",Sha256::digest(lines.as_bytes()))}});
    std::fs::write(&manifest, doc.to_string()).unwrap();
    let dry = import_showcase(&manifest, None).unwrap();
    assert!(dry.mapping_verified && dry.segments == 2 && dry.media_sha256.len() == 2);
    assert!(!out.exists());
    std::fs::write(
        &mapping,
        lines.replace("\"media_start_ms\":700", "\"media_start_ms\":730"),
    )
    .unwrap();
    assert!(import_showcase(&manifest, Some(&out))
        .unwrap_err()
        .to_string()
        .contains("sample 7"));
    assert!(!out.exists());
    std::fs::write(&mapping, lines.replace("\"schema\"", " \"schema\"")).unwrap();
    assert!(import_showcase(&manifest, Some(&out))
        .unwrap_err()
        .to_string()
        .contains("checksum"));
    std::fs::write(&mapping, &lines).unwrap();
    let actual = import_showcase(&manifest, Some(&out)).unwrap();
    assert_eq!(actual.duration_ms, 1000);
    assert!(import_showcase(&manifest, Some(&out)).is_err());
    let sp = load_screenplay(&out).unwrap();
    assert_eq!(sp.edit.scenes.len(), 2);
    assert_eq!((sp.render.width, sp.render.height), (Some(160), Some(90)));
    assert_eq!(
        CompiledStory::compile_auto(&sp, &out).unwrap().story_frames,
        10
    );

    // Two paused segments have independent source clocks. A native action
    // cannot cross the pause or reuse a different window's coordinates.
    let native = temp.join("showcase.input.jsonl");
    let mut native_lines=String::new();
    for raw_line in lines.lines() {
        let mut row:serde_json::Value=serde_json::from_str(raw_line).unwrap();
        if let Some(i)=row["media_sample_index"].as_u64() {
            row["captured_at_ms"]=json!(10_000+i*100+if i>=5 {2000}else{0});
            row["source_width"]=json!(320);
            row["source_height"]=json!(180);
            row["capture_provenance"]=json!({"kind":"native_exact_window","process_id":11,"window_handle":22});
        }
        native_lines.push_str(&format!("{row}\n"));
    }
    std::fs::write(&mapping,&native_lines).unwrap();
    doc["capture_provenance"]["sha256"]=json!(format!("{:x}",Sha256::digest(native_lines.as_bytes())));
    let events=format!("{}\n{}\n",
        json!({"kind":"click","process_id":11,"window_handle":22,"source_size":[320,180],"button":"left","modifiers":[],
            "samples":[{"unix_ms":10150,"position":[100,90]}]}),
        json!({"kind":"scroll","process_id":11,"window_handle":22,"source_size":[320,180],"modifiers":[],"lines":[0,-2],
            "samples":[{"unix_ms":12620,"position":[240,60]},{"unix_ms":12622,"position":[240,60]}]}));
    doc["capture_provenance"]["input_timeline"]=json!({"schema":"dcc-cua-native-input-v1","clock":"unix_ms",
        "path":"showcase.input.jsonl","sha256":format!("{:x}",Sha256::digest(events.as_bytes())),
        "records":2,"samples":3,"finalized":true,"truncated":false});
    std::fs::write(&manifest,doc.to_string()).unwrap();
    let mapped=temp.join("with-input.json");
    std::fs::write(&native,events.replace("12620","12630")).unwrap();
    assert!(import_showcase(&manifest,Some(&mapped)).unwrap_err().to_string().contains("checksum"));
    assert!(!mapped.exists());
    std::fs::write(&native,&events).unwrap();
    let report=import_showcase(&manifest,Some(&mapped)).unwrap();
    assert!(report.input_verified && report.mapping_verified);
    assert_eq!((report.input_actions,report.input_samples),(2,3));
    let mapped=load_screenplay(&mapped).unwrap();
    assert_eq!(mapped.edit.sources["segment_0"].events[0].source_ms(),150);
    assert_eq!(mapped.edit.sources["segment_1"].events[0].source_ms(),120);

    doc["segments"].as_array_mut().unwrap().pop();
    doc["frames"] = json!(5);
    doc["duration_ms"] = json!(500);
    doc.as_object_mut().unwrap().remove("capture_provenance");
    std::fs::write(&manifest, doc.to_string()).unwrap();
    let single = temp.join("single.json");
    let old = import_showcase(&manifest, Some(&single)).unwrap();
    assert!(!old.mapping_verified && !old.warnings.is_empty());
    assert_eq!(
        load_screenplay(&single).unwrap().recording.path,
        "showcase.mp4"
    );
}
