use rusty_opus::{Application, OpusEncoder};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{self, Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// `pad` bytes sit between the header and the stream data
fn synthetic_bank(stream_count: u32, packet: &[u8], pad: usize) -> Vec<u8> {
    let data_size = 2 + packet.len();
    let format_size = 32;
    let header_size = 16 + stream_count as usize * (4 + 2 * 8);
    let mut bank = b"ADAT".to_vec();
    bank.extend_from_slice(&0xFF02_0001u32.to_le_bytes());
    bank.extend_from_slice(&stream_count.to_le_bytes());
    bank.extend_from_slice(&(header_size as u32).to_le_bytes());
    for id in 1..=stream_count {
        bank.extend_from_slice(&((2u32 << 29) | id).to_le_bytes());
    }
    for index in 0..stream_count as usize {
        let offset = header_size + pad + index * (data_size + format_size);
        for (tag, size, offset) in [
            (0x55u64, data_size, offset),
            (0x76u64, format_size, offset + data_size),
        ] {
            let chunk = (tag << 56) | ((size as u64) << 28) | offset as u64;
            bank.extend_from_slice(&chunk.to_le_bytes());
        }
    }
    bank.resize(header_size + pad, 0);
    let mut format = [0; 32];
    format[..4].copy_from_slice(&960u32.to_le_bytes());
    format[8..10].copy_from_slice(&48_000u16.to_le_bytes());
    format[0x1C..0x1E].copy_from_slice(&[11, 1]);
    for _ in 0..stream_count {
        bank.extend_from_slice(&(packet.len() as u16).to_le_bytes());
        bank.extend_from_slice(packet);
        bank.extend_from_slice(&format);
    }
    bank
}

fn silence_packet() -> Vec<u8> {
    let mut encoder = OpusEncoder::new(48_000, 1, Application::Audio).unwrap();
    let mut opus = [0; 256];
    let packet_size = encoder.encode(&[0.0; 960], 960, &mut opus).unwrap();
    opus[..packet_size].to_vec()
}

// removed again when the test ends, passed or not
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("percystar-adat-{}-{stamp}", process::id()));
        fs::create_dir(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// a scan that never ends fails the test instead of hanging it
fn decode_audio(input: &Path, out_dir: &Path, limit: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_PercyStar"))
        .arg("--decode-audio")
        .arg(input)
        .arg(out_dir)
        .arg(limit)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(300) {
            child.kill().unwrap();
            panic!("--decode-audio did not finish");
        }
        thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn assert_silent_wav(path: &Path) {
    let wav = fs::read(path).unwrap();
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[24..28], &48_000u32.to_le_bytes());
    assert_eq!(wav.len(), 44 + 960 * 2);
}

#[test]
fn decode_audio_exports_the_first_bank_above_256_streams() {
    let packet = silence_packet();
    let mut archive = vec![0; 0x1000];
    archive.extend_from_slice(&synthetic_bank(257, &packet, 0));
    archive.resize(0x1_0000, 0);
    archive.extend_from_slice(&synthetic_bank(1, &packet, 0));

    let tmp = Scratch::new();
    let input = tmp.0.join("synthetic.rpf");
    let out_dir = tmp.0.join("wav");
    fs::write(&input, archive).unwrap();
    let output = decode_audio(&input, &out_dir, "1");
    assert_eq!(
        fs::read_dir(&out_dir).unwrap().count(),
        257,
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    for index in 0..257 {
        assert_silent_wav(&out_dir.join(format!("bank_000_off_00001000_257st_s{index:02}.wav")));
    }
}

#[test]
fn decode_audio_exports_a_large_bank_at_the_end_of_the_file_without_a_limit() {
    // 3300 streams take the header past 64 KiB and the padding puts every stream past 256 KiB
    let streams = 3300;
    let packet = silence_packet();
    let mut archive = vec![0; 0x1000];
    archive.extend_from_slice(&synthetic_bank(streams, &packet, 300 * 1024));

    let tmp = Scratch::new();
    let input = tmp.0.join("synthetic.rpf");
    let out_dir = tmp.0.join("wav");
    fs::write(&input, archive).unwrap();
    let output = decode_audio(&input, &out_dir, "0");
    assert_eq!(
        fs::read_dir(&out_dir).unwrap().count(),
        streams as usize,
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    for index in [0, streams - 1] {
        assert_silent_wav(&out_dir.join(format!("bank_000_off_00001000_{streams}st_s{index:02}.wav")));
    }
}
