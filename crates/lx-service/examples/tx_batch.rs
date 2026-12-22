//! 并发批量取母带：模拟「下载全部」时 6 路同时要 master，看成功率。
use lx_core::Result;
use lx_service::audiocache::probe_len;
use lx_userapi::{parse_script_info, UserApiRuntime};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    let path = std::env::args().nth(1).ok_or_else(|| lx_core::Error::msg("需要脚本路径"))?;
    let script = std::fs::read_to_string(&path)?;
    let meta = parse_script_info(&script)?;
    let rt = UserApiRuntime::start(script, meta, tokio::runtime::Handle::current()).await?;

    let kw = std::env::args().nth(2).unwrap_or_else(|| "许嵩".to_string());
    let found = lx_tx::search(&kw, 1, 20).await?;
    let songs: Vec<_> = found.list.iter().filter(|s| s.source == "tx").take(6).cloned().collect();
    println!("并发 {} 首，全部要 master：", songs.len());

    let futs = songs.iter().map(|s| async {
        let t = std::time::Instant::now();
        let r = rt.music_url_timed(s, "master", Duration::from_secs(20)).await;
        let ms = t.elapsed().as_millis();
        match r {
            Ok(u) => {
                let b = probe_len(&u).await.unwrap_or(0);
                let real = lx_service::settle_quality(s, "master", &u, b).await;
                format!("《{}》 {ms}ms {:.1}MB 实测={real}", s.name, b as f64 / 1048576.0)
            }
            Err(e) => format!("《{}》 {ms}ms 失败 {e}", s.name),
        }
    });
    for line in futures::future::join_all(futs).await {
        println!("  {line}");
    }
    Ok(())
}
