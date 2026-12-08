use std::env;
use std::fs;
use std::process::Command;
use std::thread;
use std::time::Instant;

const BLOCK: usize = 64 * 1024;
const MAGIC: &[u8;4] = b"NSC2";

fn main() {
    let mut args = env::args().skip(1);
    let input_path = args.next().expect("usage: nsc <input.json> [out_dir]");
    let out_dir = args.next().unwrap_or_else(|| ".".to_string());
    let input = fs::read(&input_path).expect("read input");
    fs::create_dir_all(&out_dir).expect("mkdir");

    // split blocks
    let blocks: Vec<Vec<u8>> = input.chunks(BLOCK).map(|c| c.to_vec()).collect();
    let n = blocks.len();

    // parallel mesh compression (one core per block worker thread)
    let t0 = Instant::now();
    let mut handles = Vec::new();
    for (i, b) in blocks.iter().cloned().enumerate() {
        handles.push(thread::spawn(move || {
            let mut core = Box::new(nsc::Compressor::new()); // deterministic core state
            let mut out = vec![0u8; b.len() * 2 + 1024];
            let n = core.compress(&b, &mut out).expect("compress block");
            out.truncate(n);
            (i, out)
        }));
    }
    let mut compressed_blocks = vec![Vec::new(); n];
    for h in handles {
        let (i, out) = h.join().unwrap();
        compressed_blocks[i] = out;
    }
    let comp_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // container
    let mut container = Vec::new();
    container.extend_from_slice(MAGIC);
    container.extend_from_slice(&(n as u32).to_le_bytes());
    for b in &blocks { container.extend_from_slice(&(b.len() as u32).to_le_bytes()); }
    for cb in &compressed_blocks { container.extend_from_slice(&(cb.len() as u32).to_le_bytes()); }
    for cb in &compressed_blocks { container.extend_from_slice(cb); }
    let comp_path = format!("{}/{}.nsc2", out_dir, file_name(&input_path));
    fs::write(&comp_path, &container).expect("write compressed");

    // decompress (sequential for simplicity, but blocks are independent)
    let t1 = Instant::now();
    let decoded = decode_container(&container).expect("decode");
    let decomp_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let back_path = format!("{}/{}.nsc2.decoded.json", out_dir, file_name(&input_path));
    fs::write(&back_path, &decoded).expect("write back");

    let roundtrip_ok = decoded == input;

    // system zip
    let zip_path = format!("{}/{}.system.zip", out_dir, file_name(&input_path));
    let _ = fs::remove_file(&zip_path);
    let _status = Command::new("zip").arg("-j").arg("-9").arg(&zip_path).arg(&input_path).status().expect("run zip");
    let zip_size = fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0);

    println!("INPUT={} bytes ({})", input.len(), input_path);
    println!("BLOCK_SIZE={} bytes  BLOCKS={}", BLOCK, n);
    println!("NSC2_CONTAINER={} bytes ({})", container.len(), comp_path);
    println!("NSC2_RATIO={:.2}%", (container.len() as f64 / input.len() as f64) * 100.0);
    println!("NSC2_COMPRESS_MS={:.2} (parallel mesh, {} cores/blocks)", comp_ms, n);
    println!("NSC2_DECOMPRESS_MS={:.2}", decomp_ms);
    println!("ROUNDTRIP_OK={}", roundtrip_ok);
    println!("BYTE_EQUAL={}", fs::read(&back_path).unwrap() == input);
    println!("SYSTEM_ZIP={} bytes ({})", zip_size, zip_path);
    println!("ZIP_RATIO={:.2}%", (zip_size as f64 / input.len() as f64) * 100.0);
    println!("NSC2_VS_ZIP={:+} bytes ({:+.2}%)", container.len() as i64 - zip_size as i64, ((container.len() as f64 - zip_size as f64) / zip_size as f64) * 100.0);
    println!("NSC2_PER_BLOCK_BYTES={:?}", compressed_blocks.iter().map(|b| b.len()).collect::<Vec<_>>());

    // nsc3: fixed-Huffman deflate (raw) using no_std deflate state machine
    let t2 = Instant::now();
    let mut defl = Box::new(nsc::deflate::DeflateCompressor::new());
    let mut defl_out = vec![0u8; input.len() * 2 + 1024];
    let defl_len = defl.compress_raw_deflate_fixed(&input, &mut defl_out).expect("deflate fixed");
    let defl_ms = t2.elapsed().as_secs_f64() * 1000.0;
    defl_out.truncate(defl_len);
    let defl_path = format!("{}/{}.deflate", out_dir, file_name(&input_path));
    fs::write(&defl_path, &defl_out).expect("write deflate");
    println!("NSC3_DEFLATE_FIXED={} bytes ({})", defl_len, defl_path);
    println!("NSC3_RATIO={:.2}%", (defl_len as f64 / input.len() as f64) * 100.0);
    println!("NSC3_COMPRESS_MS={:.2}", defl_ms);
    println!("NSC3_VS_ZIP={:+} bytes ({:+.2}%)", defl_len as i64 - zip_size as i64, ((defl_len as f64 - zip_size as f64) / zip_size as f64) * 100.0);

    // ZIP compatibility: wrap NSC3 deflate in ZIP container
    let crc = nsc::zip::Crc32::new().checksum(&input);
    let mut zipbuf = vec![0u8; defl_len + 4096 + file_name(&input_path).len()];
    let zlen = nsc::zip::write_zip_deflate(&mut zipbuf, &file_name(&input_path), &input, &defl_out, crc).expect("zip wrap");
    zipbuf.truncate(zlen);
    let nsc_zip_path = format!("{}/{}.nsc3.zip", out_dir, file_name(&input_path));
    fs::write(&nsc_zip_path, &zipbuf).expect("write nsc3 zip");
    println!("NSC3_ZIP={} bytes ({})", zlen, nsc_zip_path);
    println!("NSC3_ZIP_VS_SYSTEM_ZIP={:+} bytes ({:+.2}%)", zlen as i64 - zip_size as i64, ((zlen as f64 - zip_size as f64) / zip_size as f64) * 100.0);

    // interoperability test: system unzip
    let unzip_dir = format!("{}/unzip_out", out_dir);
    let _ = fs::remove_dir_all(&unzip_dir);
    fs::create_dir_all(&unzip_dir).ok();
    let unzip_t = Command::new("unzip").arg("-t").arg(&nsc_zip_path).output();
    let unzip_ok = unzip_t.as_ref().map(|o| o.status.success()).unwrap_or(false);
    let unzip_p = Command::new("unzip").arg("-p").arg(&nsc_zip_path).output();
    let unzip_bytes_match = unzip_p.as_ref().map(|o| o.status.success() && o.stdout == input).unwrap_or(false);
    println!("UNZIP_TEST_OK={}", unzip_ok);
    println!("UNZIP_BYTE_EQUAL={}", unzip_bytes_match);

    // NSC4: reverse interop / our inflate+zip reader
    let mut outbuf = vec![0u8; input.len() + 1024];
    let nsc3_read = nsc::zip::read_zip_first(&zipbuf, &mut outbuf).ok();
    let nsc3_inflate_ok = nsc3_read.map(|m| &outbuf[..m] == &input[..]).unwrap_or(false);
    println!("NSC4_READ_NSC3_ZIP_OK={}", nsc3_inflate_ok);

    let syszip_bytes = fs::read(&zip_path).unwrap_or_default();
    let sys_read = nsc::zip::read_zip_first(&syszip_bytes, &mut outbuf).ok();
    let sys_inflate_ok = sys_read.map(|m| &outbuf[..m] == &input[..]).unwrap_or(false);
    println!("NSC4_READ_SYSTEM_ZIP_OK={}", sys_inflate_ok);

    // raw deflate inflate roundtrip (NSC3 fixed stream)
    let mut raw_out = vec![0u8; input.len() + 1024];
    let raw_n = nsc::inflate::inflate_raw(&defl_out, &mut raw_out).expect("inflate raw nsc3");
    println!("NSC4_INFLATE_NSC3_RAW_OK={}", &raw_out[..raw_n] == &input[..]);

    // NSC5 matrix
    println!();
    println!("=== NSC5 MATRIX (deflate-compatible, 32KiB window) ===");
    println!("CONFIG\tBYTES\tRATIO%\tVS_FAST\tMS\tROUNDTRIP\tUNZIP_OK\t(chain,targets,width,nice,lazy,split,block,cost_iters)");

    let mut configs: Vec<(&str, nsc::deflate::SearchConfig)> = Vec::new();
    // baseline
    configs.push(("fast(baseline)", nsc::deflate::SearchConfig::fast()));
    // +multi-search targets (keep greedy parse, add targets+depth)
    let mut c_targets = nsc::deflate::SearchConfig::fast();
    c_targets.search_targets = 16;
    c_targets.chain_depth = 64;
    c_targets.nice_len = 258;
    configs.push(("+multi_search_t16_d64", c_targets));
    // +iter2 (cost-model reparse, greedy)
    let mut c_iter2 = c_targets;
    c_iter2.cost_model_iters = 2;
    configs.push(("+iter2_cost_model", c_iter2));
    // +fixed block split (16KB blocks, greedy/fast search)
    let mut c_split = nsc::deflate::SearchConfig::fast();
    c_split.block_split = nsc::deflate::BlockSplit::FixedBytes;
    c_split.block_size = 16 * 1024;
    configs.push(("+fixed_block_16k", c_split));
    // +aggressive width (DP-lite width=16)
    let mut c_w16 = nsc::deflate::SearchConfig::fast();
    c_w16.search_targets = 16;
    c_w16.chain_depth = 64;
    c_w16.parse_width = 16;
    c_w16.nice_len = 258;
    configs.push(("+aggressive_width_w16", c_w16));
    // +aggressive width 64
    let mut c_w64 = c_w16;
    c_w64.parse_width = 64;
    c_w64.search_targets = 64;
    c_w64.chain_depth = 128;
    configs.push(("+aggressive_width_w64_t64", c_w64));
    // combined max
    let mut c_max = nsc::deflate::SearchConfig::fast();
    c_max.search_targets = 64;
    c_max.chain_depth = 128;
    c_max.parse_width = 64;
    c_max.nice_len = 258;
    c_max.lazy_matching = true;
    c_max.block_split = nsc::deflate::BlockSplit::FixedBytes;
    c_max.block_size = 16 * 1024;
    c_max.cost_model_iters = 2;
    configs.push(("max_combined", c_max));
    // presets for reference
    configs.push(("preset_balanced", nsc::deflate::SearchConfig::balanced()));
    configs.push(("preset_wide", nsc::deflate::SearchConfig::wide()));

    let mut baseline_bytes: Option<usize> = None;
    let mut selected_out: Vec<u8> = Vec::new();
    let mut selected_label = String::new();
    let mut selected_len: usize = 0;

    for (label, cfg) in configs.iter() {
        let t3 = Instant::now();
        let mut defl5 = Box::new(nsc::deflate::DeflateCompressor::new());
        let mut out5 = vec![0u8; input.len() * 2 + 65536];
        let n5 = match defl5.compress_raw_deflate_dynamic_with_config(&input, &mut out5, *cfg) {
            Ok(n) => n,
            Err(e) => { println!("{}\tERR\t{:?}", label, e); continue; }
        };
        let ms = t3.elapsed().as_secs_f64() * 1000.0;
        out5.truncate(n5);

        // roundtrip via our inflate
        let mut raw_chk = vec![0u8; input.len() + 4096];
        let rt_ok = match nsc::inflate::inflate_raw(&out5, &mut raw_chk) {
            Ok(rn) => &raw_chk[..rn] == &input[..],
            Err(_) => false,
        };

        // zip+unzip interop
        let mut zipbuf5 = vec![0u8; n5 + 4096 + file_name(&input_path).len()];
        let z5len = nsc::zip::write_zip_deflate(&mut zipbuf5, &file_name(&input_path), &input, &out5, crc).expect("zip wrap nsc5");
        zipbuf5.truncate(z5len);
        let nsc5_zip_path = format!("{}/{}.nsc5.{}.zip", out_dir, file_name(&input_path), sanitize(label));
        fs::write(&nsc5_zip_path, &zipbuf5).expect("write nsc5 zip");
        let unzip_t5 = Command::new("unzip").arg("-t").arg(&nsc5_zip_path).output();
        let unzip_ok5 = unzip_t5.as_ref().map(|o| o.status.success()).unwrap_or(false);
        let unzip_p5 = Command::new("unzip").arg("-p").arg(&nsc5_zip_path).output();
        let unzip_bytes_match5 = unzip_p5.as_ref().map(|o| o.status.success() && o.stdout == input).unwrap_or(false);
        let unzip_ok = unzip_ok5 && unzip_bytes_match5;

        if baseline_bytes.is_none() { baseline_bytes = Some(n5); }
        let base = baseline_bytes.unwrap_or(n5);
        let delta = n5 as i64 - base as i64;
        let delta_pct = (delta as f64 / (base as f64).max(1.0)) * 100.0;
        println!("{}\t{}\t{:.2}%\t{:+} ({:+.2}%)\t{:.2}\t{}\t{}\t({}, {}, {}, {}, {}, {:?}, {}, {})",
            label, n5, (n5 as f64 / input.len() as f64) * 100.0,
            delta, delta_pct, ms, rt_ok, unzip_ok,
            cfg.chain_depth, cfg.search_targets, cfg.parse_width, cfg.nice_len, cfg.lazy_matching,
            cfg.block_split, cfg.block_size, cfg.cost_model_iters);

        if label == &"max_combined" || selected_out.is_empty() {
            selected_out = out5.clone();
            selected_label = label.to_string();
            selected_len = n5;
        }
    }

    // write selected
    let defl5_path = format!("{}/{}.nsc5.deflate", out_dir, file_name(&input_path));
    fs::write(&defl5_path, &selected_out).expect("write deflate5");
    println!();
    println!("NSC5_SELECTED={}", selected_label);
    println!("NSC5_DEFLATE_DYNAMIC={} bytes ({})", selected_len, defl5_path);
    println!("NSC5_RATIO={:.2}%", (selected_len as f64 / input.len() as f64) * 100.0);
    println!("NSC5_VS_NSC3={:+} bytes ({:+.2}%)", selected_len as i64 - defl_len as i64, ((selected_len as f64 - defl_len as f64) / (defl_len as f64).max(1.0)) * 100.0);
    println!("NSC5_VS_ZIP={:+} bytes ({:+.2}%)", selected_len as i64 - zip_size as i64, ((selected_len as f64 - zip_size as f64) / (zip_size as f64).max(1.0)) * 100.0);

    // NSC4/NSC5 zip compat for selected
    let mut zipbuf5 = vec![0u8; selected_len + 4096 + file_name(&input_path).len()];
    let z5len = nsc::zip::write_zip_deflate(&mut zipbuf5, &file_name(&input_path), &input, &selected_out, crc).expect("zip wrap nsc5");
    zipbuf5.truncate(z5len);
    let nsc5_zip_path = format!("{}/{}.nsc5.zip", out_dir, file_name(&input_path));
    fs::write(&nsc5_zip_path, &zipbuf5).expect("write nsc5 zip");
    let nsc5_read = nsc::zip::read_zip_first(&zipbuf5, &mut outbuf).ok();
    let nsc5_inflate_ok = nsc5_read.map(|m| &outbuf[..m] == &input[..]).unwrap_or(false);
    println!("NSC4_READ_NSC5_ZIP_OK={}", nsc5_inflate_ok);
    let raw5_n = nsc::inflate::inflate_raw(&selected_out, &mut raw_out).expect("inflate raw nsc5");
    println!("NSC4_INFLATE_NSC5_RAW_OK={}", &raw_out[..raw5_n] == &input[..]);
    let unzip_t5 = Command::new("unzip").arg("-t").arg(&nsc5_zip_path).output();
    let unzip_ok5 = unzip_t5.as_ref().map(|o| o.status.success()).unwrap_or(false);
    let unzip_p5 = Command::new("unzip").arg("-p").arg(&nsc5_zip_path).output();
    let unzip_bytes_match5 = unzip_p5.as_ref().map(|o| o.status.success() && o.stdout == input).unwrap_or(false);
    println!("UNZIP_NSC5_TEST_OK={}", unzip_ok5);
    println!("UNZIP_NSC5_BYTE_EQUAL={}", unzip_bytes_match5);
}

fn decode_container(buf: &[u8]) -> Result<Vec<u8>, String> {
    if buf.len() < 8 || &buf[0..4] != MAGIC { return Err("bad magic".into()); }
    let n = u32::from_le_bytes(buf[4..8].try_into().unwrap()) as usize;
    let mut o = 8usize;
    let mut orig_sizes = Vec::new();
    for _ in 0..n { orig_sizes.push(u32::from_le_bytes(buf[o..o+4].try_into().unwrap()) as usize); o+=4; }
    let mut comp_sizes = Vec::new();
    for _ in 0..n { comp_sizes.push(u32::from_le_bytes(buf[o..o+4].try_into().unwrap()) as usize); o+=4; }
    let mut out = Vec::new();
    for i in 0..n {
        let cb = &buf[o..o+comp_sizes[i]]; o += comp_sizes[i];
        let mut core = Box::new(nsc::Compressor::new());
        let mut dst = vec![0u8; orig_sizes[i] + 1024];
        let m = core.decompress(cb, &mut dst).map_err(|e| format!("{:?}", e))?;
        if m != orig_sizes[i] { return Err(format!("size mismatch {} != {}", m, orig_sizes[i])); }
        out.extend_from_slice(&dst[..m]);
    }
    Ok(out)
}

fn file_name(p: &str) -> String {
    std::path::Path::new(p).file_name().unwrap().to_string_lossy().to_string()
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c=='-' || c=='_' { c } else { '_' }).collect()
}
