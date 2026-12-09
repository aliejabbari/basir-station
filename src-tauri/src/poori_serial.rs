use serde::Serialize;
use std::io;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const BASIR_HEADER: &[u8] = &[0xfa, 0x70];
const POORI_HEADER: &[u8] = &[0xaa, 0x55, 0xc0, 0x1c];

#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    Listen,
    Poori,
    Basir,
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct Stats {
    running: bool,
    elapsed_ms: u64,
    rx_bytes: u64,
    poori_rx: u64,
    basir_rx: u64,
    tx: u64,
    crc_errors: u64,
    discarded: u64,
    last_rx_ms: Option<u64>,
    max_gap_ms: u64,
    last_hex: String,
    last_time_sec: Option<f32>,
    last_status: Option<u8>,
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct SerialBench {
    stop: Arc<AtomicBool>,
    stats: Arc<Mutex<Stats>>,
    worker: Option<JoinHandle<()>>,
}

impl SerialBench {
    pub(crate) fn ports() -> Result<Vec<String>, String> {
        let mut ports = serialport::available_ports().map_err(|err| err.to_string())?;
        let is_usb = |p: &serialport::SerialPortInfo| {
            matches!(p.port_type, serialport::SerialPortType::UsbPort(_))
        };
        ports.sort_by(|a, b| {
            is_usb(b)
                .cmp(&is_usb(a))
                .then(a.port_name.cmp(&b.port_name))
        });
        ports.dedup_by(|a, b| a.port_name == b.port_name);
        Ok(ports.into_iter().map(|p| p.port_name).collect())
    }

    pub(crate) fn start(&mut self, port: String, role: Role) -> Result<(), String> {
        if self.worker.as_ref().is_some_and(|t| !t.is_finished()) {
            return Err("A serial test is already running.".into());
        }
        if !Self::ports()?.contains(&port) {
            return Err("The selected local serial port is no longer available.".into());
        }
        let wire = serialport::new(port, 115_200)
            .data_bits(serialport::DataBits::Eight)
            .parity(serialport::Parity::None)
            .stop_bits(serialport::StopBits::One)
            .flow_control(serialport::FlowControl::None)
            .timeout(Duration::from_millis(5))
            .open()
            .map_err(|err| err.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Mutex::new(Stats {
            running: true,
            ..Stats::default()
        }));
        let (worker_stop, worker_stats) = (stop.clone(), stats.clone());
        let worker = thread::Builder::new()
            .name("poori-serial".into())
            .spawn(move || {
                let result = run(wire, role, &worker_stop, &worker_stats);
                let mut final_stats = worker_stats.lock().unwrap();
                final_stats.running = false;
                final_stats.error = result.err().map(|err| err.to_string());
            })
            .map_err(|e| e.to_string())?;
        self.worker = Some(worker);
        self.stop = stop;
        self.stats = stats;
        Ok(())
    }

    pub(crate) fn snapshot(&self) -> Stats {
        self.stats.lock().unwrap().clone()
    }

    pub(crate) fn close(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for SerialBench {
    fn drop(&mut self) {
        self.close();
    }
}

fn crc(data: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 == 0 {
                crc << 1
            } else {
                (crc << 1) ^ 0x1021
            };
        }
    }
    crc
}

fn poori_frame(time: f32) -> [u8; 73] {
    let mut out = [0; 73];
    out[..4].copy_from_slice(POORI_HEADER);
    // Command byte stays zero. All telemetry is synthetic and fixed except time.
    for (field, value) in [time, 35.705, 51.390, 500.0, 1725.0]
        .into_iter()
        .enumerate()
    {
        let start = 5 + field * 4;
        out[start..start + 4].copy_from_slice(&value.to_le_bytes());
    }
    let check = crc(&out[2..71]);
    out[71..].copy_from_slice(&check.to_be_bytes());
    out
}

fn basir_frame(time: f32) -> [u8; 62] {
    let mut out = [0; 62];
    out[..2].copy_from_slice(BASIR_HEADER);
    for (field, value) in [time, 999.0, 999.0].into_iter().enumerate() {
        let start = 4 + field * 4;
        out[start..start + 4].copy_from_slice(&value.to_le_bytes());
    }
    let check = crc(&out[..60]);
    out[60..].copy_from_slice(&check.to_be_bytes());
    out
}

fn decode(buf: &mut Vec<u8>, stats: &mut Stats, elapsed_ms: u64, echo: &mut f32) {
    while buf.len() >= 4 {
        let (len, begin, time, poori) = if buf.starts_with(POORI_HEADER) {
            (73, 2, 5, true)
        } else if buf.starts_with(BASIR_HEADER) {
            (62, 0, 4, false)
        } else {
            stats.discarded += 1;
            buf.remove(0);
            continue;
        };
        if buf.len() < len {
            break;
        }
        let end = len - 2;
        if crc(&buf[begin..end]) != u16::from_be_bytes([buf[end], buf[end + 1]]) {
            stats.crc_errors += 1;
            buf.remove(0);
            continue;
        }
        let decoded = f32::from_le_bytes(buf[time..time + 4].try_into().unwrap());
        if poori {
            stats.poori_rx += 1;
            if decoded.is_finite() {
                *echo = decoded;
            }
        } else {
            stats.basir_rx += 1;
        }
        if let Some(last) = stats.last_rx_ms {
            stats.max_gap_ms = stats.max_gap_ms.max(elapsed_ms - last);
        }
        stats.last_rx_ms = Some(elapsed_ms);
        stats.last_time_sec = decoded.is_finite().then_some(decoded);
        stats.last_status = (!poori).then_some(buf[2]);
        stats.last_hex = buf[..len]
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        buf.drain(..len);
    }
}

fn run(
    mut port: Box<dyn serialport::SerialPort>,
    role: Role,
    stop: &AtomicBool,
    stats: &Mutex<Stats>,
) -> io::Result<()> {
    let start = Instant::now();
    let period = Duration::from_millis(if role == Role::Poori { 10 } else { 100 });
    let mut next = start;
    let mut echo = 0.0;
    let mut buf = Vec::new();
    let mut chunk = [0; 512];
    let mut current = Stats {
        running: true,
        ..Stats::default()
    };
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        current.elapsed_ms = start.elapsed().as_millis() as u64;
        if role != Role::Listen && now >= next {
            if role == Role::Poori {
                port.write_all(&poori_frame(start.elapsed().as_secs_f32()))?;
            } else {
                port.write_all(&basir_frame(echo))?;
            }
            current.tx += 1;
            next += period;
            if next <= now {
                next = now + period;
            }
        }
        match port.read(&mut chunk) {
            Ok(size) => {
                current.rx_bytes += size as u64;
                buf.extend_from_slice(&chunk[..size]);
                decode(
                    &mut buf,
                    &mut current,
                    start.elapsed().as_millis() as u64,
                    &mut echo,
                );
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::WouldBlock
                ) => {}
            Err(err) => return Err(err),
        }
        current.elapsed_ms = start.elapsed().as_millis() as u64;
        *stats.lock().unwrap() = current.clone();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_vectors_and_split_stream() {
        assert_eq!(crc(b"123456789"), 0x29b1);
        let poori = poori_frame(42.0);
        let basir = basir_frame(42.0);
        assert_eq!(&poori[71..], &[0x6c, 0x3d]);
        assert_eq!(&basir[60..], &[0xff, 0x49]);
        let mut stats = Stats::default();
        let mut echo = 0.0;
        let mut buffer = vec![0x21, 0x43];
        buffer.extend_from_slice(&poori[..12]);
        decode(&mut buffer, &mut stats, 10, &mut echo);
        assert_eq!(stats.poori_rx, 0);
        buffer.extend_from_slice(&poori[12..]);
        buffer.extend(basir);
        decode(&mut buffer, &mut stats, 20, &mut echo);
        assert_eq!((stats.poori_rx, stats.basir_rx, stats.discarded), (1, 1, 2));
        assert_eq!(echo, 42.0);
        assert_eq!(stats.last_status, Some(0));
        assert!(buffer.is_empty());
        let mut corrupt = basir;
        corrupt[60] ^= 1;
        buffer.extend(corrupt);
        buffer.extend(basir);
        decode(&mut buffer, &mut stats, 40, &mut echo);
        assert_eq!(
            (stats.basir_rx, stats.crc_errors, stats.max_gap_ms),
            (2, 1, 20)
        );
    }

    #[cfg(unix)]
    #[test]
    fn simulated_devices_exchange_packets_through_a_terminal_pair() {
        use serialport::{SerialPort, TTYPort};
        let (mut link_a, mut link_b) = TTYPort::pair().unwrap();
        for port in [&mut link_a, &mut link_b] {
            port.set_timeout(Duration::from_millis(5)).unwrap();
        }
        let stop = AtomicBool::new(false);
        let stats_a = Mutex::new(Stats::default());
        let stats_b = Mutex::new(Stats::default());
        thread::scope(|scope| {
            let a = scope.spawn(|| run(Box::new(link_a), Role::Poori, &stop, &stats_a));
            let b = scope.spawn(|| run(Box::new(link_b), Role::Basir, &stop, &stats_b));
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if stats_a.lock().unwrap().basir_rx >= 3 && stats_b.lock().unwrap().poori_rx >= 10 {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            stop.store(true, Ordering::Relaxed);
            // Closing a pseudo-terminal can wake the other side with a hangup.
            let _ = a.join().unwrap();
            let _ = b.join().unwrap();
        });
        let a = stats_a.into_inner().unwrap();
        let b = stats_b.into_inner().unwrap();
        assert!(
            a.basir_rx >= 3 && b.poori_rx >= 10,
            "RX: {} and {}",
            a.basir_rx,
            b.poori_rx
        );
        assert_eq!(a.crc_errors + b.crc_errors + a.discarded + b.discarded, 0);
    }
}
