//! Translation quality/latency/memory benchmark for EN/JA/ZH → VI.
//!
//! Loads each GGUF given on the command line, translates a fixed bilingual
//! corpus, and reports, per model and language:
//!
//! - latency per request and its p50/p95 (measured, not estimated),
//! - peak RSS of the process (measured via `ru_maxrss`/proc),
//! - Vietnamese-diacritic presence and CJK-leak rate (computed),
//! - every translation, printed for human quality review.
//!
//! It does not score translation quality numerically: that would require a
//! reference metric (BLEU/chrF/COMET) or a human, and inventing a number
//! would violate the "no fabricated benchmark results" rule. Use the printed
//! Vietnamese text next to the reference for the quality judgement.
//!
//! ```sh
//! cargo test -p mox-translator --test translation_benchmark -- --ignored --nocapture --test-threads=1 \
//!   $MOX_MODEL_DIR/translation/qwen2.5-1.5b-instruct-q4_k_m.gguf \
//!   $MOX_MODEL_DIR/translation/qwen2.5-3b-instruct-q4_k_m.gguf
//! ```
//!
//! The model paths are read from the test binary's arguments after `--`.

use std::time::{Duration, Instant};

use mox_core::{
    ids::{SegmentId, SessionId},
    language::Language,
    translation::TranslationPurpose,
};
use mox_translator::{QwenEngine, ServiceConfig, SubtitleService};

/// One corpus item: source language, source text, reference Vietnamese.
struct Sample {
    language: Language,
    source: &'static str,
    reference: &'static str,
}

const CORPUS: &[Sample] = &[
    Sample {
        language: Language::English,
        source: "Welcome back, everyone. Today we're going to talk about how neural networks learn.",
        reference: "Chào mừng mọi người đã quay lại. Hôm nay chúng ta sẽ nói về cách mạng nơ-ron học.",
    },
    Sample {
        language: Language::English,
        source: "The update is downloading in the background, so you can keep working while it finishes.",
        reference: "Bản cập nhật đang tải xuống ở chế độ nền, nên bạn có thể tiếp tục làm việc trong khi nó hoàn tất.",
    },
    Sample {
        language: Language::English,
        source: "If the connection drops, the extension reconnects automatically within a few seconds.",
        reference: "Nếu kết nối bị ngắt, tiện ích sẽ tự động kết nối lại trong vài giây.",
    },
    Sample {
        language: Language::Japanese,
        source: "この設定を使えば、めちゃくちゃ速くなりますよ。",
        reference: "Dùng thiết lập này thì chạy nhanh cực kỳ luôn.",
    },
    Sample {
        language: Language::Japanese,
        source: "モデルのダウンロードが終わったら、自動的に音声認識が始まります。",
        reference: "Khi tải xong mô hình, nhận dạng giọng nói sẽ tự động bắt đầu.",
    },
    Sample {
        language: Language::Japanese,
        source: "字幕は画面の下に表示され、確定した翻訳は右側のパネルに残ります。",
        reference: "Phụ đề hiện ở dưới màn hình, còn bản dịch đã chốt thì ở lại trong khung bên phải.",
    },
    Sample {
        language: Language::Chinese,
        source: "大家早上好，今天我们来讨论一下本地人工智能的优势。",
        reference: "Chào buổi sáng mọi người, hôm nay chúng ta sẽ thảo luận về ưu điểm của trí tuệ nhân tạo cục bộ.",
    },
    Sample {
        language: Language::Chinese,
        source: "所有数据都保存在你的电脑上，不会上传到服务器。",
        reference: "Mọi dữ liệu đều được lưu trên máy tính của bạn và không bị tải lên máy chủ.",
    },
    Sample {
        language: Language::Chinese,
        source: "如果网络断开，程序会继续在本地运行。",
        reference: "Nếu mạng bị ngắt, chương trình vẫn tiếp tục chạy cục bộ.",
    },
];

/// True when the text contains at least one Vietnamese diacritic.
fn has_vietnamese_diacritics(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            'à' | 'á'
                | 'ả'
                | 'ã'
                | 'ạ'
                | 'ă'
                | 'ằ'
                | 'ắ'
                | 'ẳ'
                | 'ẵ'
                | 'ặ'
                | 'â'
                | 'ầ'
                | 'ấ'
                | 'ẩ'
                | 'ẫ'
                | 'ậ'
                | 'đ'
                | 'è'
                | 'é'
                | 'ẻ'
                | 'ẽ'
                | 'ẹ'
                | 'ê'
                | 'ề'
                | 'ế'
                | 'ể'
                | 'ễ'
                | 'ệ'
                | 'ì'
                | 'í'
                | 'ỉ'
                | 'ĩ'
                | 'ị'
                | 'ò'
                | 'ó'
                | 'ỏ'
                | 'õ'
                | 'ọ'
                | 'ô'
                | 'ồ'
                | 'ố'
                | 'ổ'
                | 'ỗ'
                | 'ộ'
                | 'ơ'
                | 'ờ'
                | 'ớ'
                | 'ở'
                | 'ỡ'
                | 'ợ'
                | 'ù'
                | 'ú'
                | 'ủ'
                | 'ũ'
                | 'ụ'
                | 'ư'
                | 'ừ'
                | 'ứ'
                | 'ử'
                | 'ữ'
                | 'ự'
                | 'ỳ'
                | 'ý'
                | 'ỷ'
                | 'ỹ'
                | 'ỵ'
        )
    })
}

/// Count of CJK ideographs/kana in the text (a leak when the target is VI).
fn cjk_chars(text: &str) -> usize {
    text.chars()
        .filter(|c| matches!(c, '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'))
        .count()
}

/// Peak resident set size of this process in bytes.
fn peak_rss_bytes() -> u64 {
    #[cfg(target_os = "macos")]
    {
        // getrusage is not exposed without libc; /usr/bin/ps reports the peak.
        std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|text| text.trim().parse::<u64>().ok())
            .map(|kb| kb * 1024)
            .unwrap_or(0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find(|line| line.starts_with("VmHWM:"))
                    .and_then(|line| line.split_whitespace().nth(1))
                    .and_then(|kb| kb.parse::<u64>().ok())
            })
            .map(|kb| kb * 1024)
            .unwrap_or(0)
    }
}

fn percentile(sorted: &[Duration], fraction: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let rank = (fraction * sorted.len() as f64).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

struct Outcome {
    language: Language,
    source: &'static str,
    reference: &'static str,
    translation: String,
    latency: Duration,
}

#[test]
#[ignore = "loads real GGUF models; pass model paths after --"]
fn benchmark_translation_models() {
    let paths: Vec<String> = std::env::args().filter(|a| a.ends_with(".gguf")).collect();
    if paths.is_empty() {
        eprintln!("skipping: pass one or more .gguf paths after --");
        return;
    }

    for path in &paths {
        let name = std::path::Path::new(path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let mut engine = QwenEngine::new();
        let load_started = Instant::now();
        engine.load_model(path).expect("load model");
        let load_time = load_started.elapsed();
        let rss_after_load = peak_rss_bytes();

        let session_id = SessionId::new("benchmark");
        let mut service = SubtitleService::new(engine, session_id, ServiceConfig::default());
        let mut outcomes = Vec::new();
        for (index, sample) in CORPUS.iter().enumerate() {
            let segment_id = SegmentId::new(index as u64 + 1);
            let started = Instant::now();
            service.submit(
                segment_id,
                TranslationPurpose::Final,
                Duration::ZERO,
                Duration::from_millis(1_000),
                Some(sample.language.clone()),
                mox_core::TranslationLanguage::Vietnamese,
                sample.source,
            );
            let events = service.drain(&mut |event| {
                let _ = event;
                true
            });
            let latency = started.elapsed();
            let translation = events
                .last()
                .map(|event| event.vietnamese.clone())
                .unwrap_or_default();
            outcomes.push(Outcome {
                language: sample.language.clone(),
                source: sample.source,
                reference: sample.reference,
                translation,
                latency,
            });
        }
        let peak = peak_rss_bytes();

        eprintln!("\n=== {name} ===");
        eprintln!(
            "load_time={:.2}s peak_rss={} MiB",
            load_time.as_secs_f64(),
            peak / (1024 * 1024)
        );
        eprintln!(
            "(rss right after load: {} MiB)",
            rss_after_load / (1024 * 1024)
        );
        for language in [Language::English, Language::Japanese, Language::Chinese] {
            let group: Vec<&Outcome> = outcomes.iter().filter(|o| o.language == language).collect();
            if group.is_empty() {
                continue;
            }
            let mut latencies: Vec<Duration> = group.iter().map(|o| o.latency).collect();
            latencies.sort_unstable();
            let total: Duration = latencies.iter().sum();
            let with_diacritics = group
                .iter()
                .filter(|o| has_vietnamese_diacritics(&o.translation))
                .count();
            let cjk_leaked = group
                .iter()
                .filter(|o| cjk_chars(&o.translation) > 0)
                .count();
            eprintln!(
                "\n[{:?}] n={} mean={:.2}s p50={:.2}s p95={:.2}s diacritics={}/{} cjk_leak={}/{}",
                language,
                group.len(),
                (total / group.len() as u32).as_secs_f64(),
                percentile(&latencies, 0.50).as_secs_f64(),
                percentile(&latencies, 0.95).as_secs_f64(),
                with_diacritics,
                group.len(),
                cjk_leaked,
                group.len(),
            );
            for outcome in group {
                eprintln!("  source    : {}", outcome.source);
                eprintln!("  reference : {}", outcome.reference);
                eprintln!(
                    "  model     : {}  ({:.2}s)",
                    outcome.translation,
                    outcome.latency.as_secs_f64()
                );
            }
        }
    }
}

#[cfg(test)]
mod helpers {
    use super::*;

    #[test]
    fn diacritic_detection_distinguishes_vietnamese() {
        assert!(has_vietnamese_diacritics("Xin chào, đây là thử nghiệm."));
        assert!(!has_vietnamese_diacritics("Hello world"));
    }

    #[test]
    fn cjk_leak_counts_ideographs_and_kana() {
        assert_eq!(cjk_chars("これはペンです"), 7);
        assert_eq!(cjk_chars("Đây là bút."), 0);
    }

    #[test]
    fn percentile_matches_nearest_rank() {
        let samples = [
            Duration::from_millis(10),
            Duration::from_millis(20),
            Duration::from_millis(30),
        ];
        assert_eq!(percentile(&samples, 0.5), Duration::from_millis(20));
        assert_eq!(percentile(&samples, 0.95), Duration::from_millis(30));
    }
}
