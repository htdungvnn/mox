fn main() {
    let root = std::env::temp_dir().join("mox-repro-models");
    let manager = mox_ui::models::ModelManager::discover(&root);
    let started = manager.start_download("ggml-tiny");
    println!("started={started}");
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(300));
        for row in manager.rows() {
            if row.id.as_str() == "ggml-tiny" {
                println!("job={:?} status={}", row.job, row.status_label());
            }
        }
    }
}
