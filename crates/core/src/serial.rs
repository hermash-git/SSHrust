//! Port série (étape 24b) : réglages de la ligne, liste des ports et liaison ouverte.
//!
//! La crate `serialport` est bloquante : la liaison lit dans un fil dédié (délai de lecture
//! court pour voir la demande d'arrêt) et écrit dans un autre, pour ne jamais bloquer la tâche
//! asynchrone de la session. Rien ne passe par le réseau : c'est un câble local.

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::{Error, Result};

/// Erreur de la bibliothèque série, gardée dans `Error::Serial` (l’app la traduit).
pub use serialport::{Error as PortError, ErrorKind as PortErrorKind};

/// Débits proposés dans le formulaire (un autre débit peut être écrit dans le fichier).
pub const COMMON_BAUD_RATES: [u32; 12] = [
    300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115_200, 230_400, 460_800, 921_600,
];

/// Délai de lecture : le fil de lecture vérifie la demande d'arrêt au moins aussi souvent.
const READ_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Parity {
    #[default]
    None,
    Odd,
    Even,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlowControl {
    #[default]
    None,
    /// XON / XOFF.
    Software,
    /// RTS / CTS.
    Hardware,
}

/// Réglages de la ligne série (`[hosts.serial]`). Le nom du port est l'adresse de l'hôte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SerialSettings {
    #[serde(default = "default_baud")]
    pub baud: u32,
    /// 5 à 8.
    #[serde(default = "default_data_bits")]
    pub data_bits: u8,
    #[serde(default)]
    pub parity: Parity,
    /// 1 ou 2.
    #[serde(default = "default_stop_bits")]
    pub stop_bits: u8,
    #[serde(default)]
    pub flow: FlowControl,
}

fn default_baud() -> u32 {
    9600
}

fn default_data_bits() -> u8 {
    8
}

fn default_stop_bits() -> u8 {
    1
}

impl Default for SerialSettings {
    /// 9600 8N1 sans contrôle de flux : la console des équipements réseau.
    fn default() -> Self {
        Self {
            baud: default_baud(),
            data_bits: default_data_bits(),
            parity: Parity::None,
            stop_bits: default_stop_bits(),
            flow: FlowControl::None,
        }
    }
}

impl SerialSettings {
    /// Notation habituelle : `9600 8N1`.
    pub fn summary(&self) -> String {
        let parity = match self.parity {
            Parity::None => 'N',
            Parity::Odd => 'O',
            Parity::Even => 'E',
        };
        format!("{} {}{parity}{}", self.baud, self.data_bits, self.stop_bits)
    }

    /// Réglages acceptés par les pilotes série (le fichier peut avoir été modifié à la main).
    pub fn is_valid(&self) -> bool {
        self.baud > 0 && (5..=8).contains(&self.data_bits) && matches!(self.stop_bits, 1 | 2)
    }

    fn data_bits(&self) -> serialport::DataBits {
        match self.data_bits {
            5 => serialport::DataBits::Five,
            6 => serialport::DataBits::Six,
            7 => serialport::DataBits::Seven,
            _ => serialport::DataBits::Eight,
        }
    }
}

/// Ports série de cette machine (`/dev/ttyUSB0`, `COM3`…), triés. Vide si la liste ne peut
/// pas être lue : le nom se tape alors à la main.
pub fn list_ports() -> Vec<String> {
    // Sans libudev, `serialport` lit /sys/class/tty et PANIQUE si le dossier manque
    // (certains conteneurs).
    #[cfg(target_os = "linux")]
    if !std::path::Path::new("/sys/class/tty").is_dir() {
        return Vec::new();
    }
    let mut ports: Vec<String> = serialport::available_ports()
        .map(|ports| ports.into_iter().map(|p| p.port_name).collect())
        .unwrap_or_default();
    ports.sort();
    ports.dedup();
    ports
}

/// Ce que la liaison reçoit.
#[derive(Debug, PartialEq, Eq)]
pub enum SerialEvent {
    Data(Vec<u8>),
    /// Liaison perdue (câble débranché…) : texte du système.
    Lost(String),
}

/// Liaison série ouverte. La détruire arrête ses deux fils sans les attendre ; `close` les
/// attend, pour que le port (verrouillé en exclusif) soit libre au retour.
pub struct SerialLink {
    events: UnboundedReceiver<SerialEvent>,
    /// `None` après `close` : le fil d'écriture voit son canal fermé.
    writes: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    stop: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl SerialLink {
    /// Ouvre `port` avec les réglages donnés (bloquant : appeler hors de la boucle
    /// asynchrone, par exemple dans `spawn_blocking`).
    pub fn open(port: &str, settings: &SerialSettings) -> Result<Self> {
        let serial = |source| Error::Serial {
            port: port.to_owned(),
            source,
        };
        if !settings.is_valid() {
            return Err(serial(serialport::Error::new(
                serialport::ErrorKind::InvalidInput,
                format!("invalid line settings {}", settings.summary()),
            )));
        }
        let mut reader = serialport::new(port, settings.baud)
            .data_bits(settings.data_bits())
            .parity(match settings.parity {
                Parity::None => serialport::Parity::None,
                Parity::Odd => serialport::Parity::Odd,
                Parity::Even => serialport::Parity::Even,
            })
            .stop_bits(if settings.stop_bits == 2 {
                serialport::StopBits::Two
            } else {
                serialport::StopBits::One
            })
            .flow_control(match settings.flow {
                FlowControl::None => serialport::FlowControl::None,
                FlowControl::Software => serialport::FlowControl::Software,
                FlowControl::Hardware => serialport::FlowControl::Hardware,
            })
            .timeout(READ_TIMEOUT)
            .open()
            .map_err(serial)?;
        let mut writer = reader.try_clone().map_err(serial)?;

        let stop = Arc::new(AtomicBool::new(false));
        let (events_tx, events) = unbounded_channel();
        let stopped = stop.clone();
        let read_thread = std::thread::Builder::new()
            .name("sshrust-serial-read".into())
            .spawn(move || {
                let mut buffer = vec![0u8; 4096];
                while !stopped.load(Ordering::Relaxed) {
                    match reader.read(&mut buffer) {
                        Ok(0) => {}
                        Ok(n) => {
                            if events_tx
                                .send(SerialEvent::Data(buffer[..n].to_vec()))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::TimedOut
                                    | std::io::ErrorKind::WouldBlock
                                    | std::io::ErrorKind::Interrupted
                            ) => {}
                        Err(e) => {
                            let _ = events_tx.send(SerialEvent::Lost(e.to_string()));
                            break;
                        }
                    }
                }
            })
            .map_err(|e| serial(e.into()))?;

        let (writes, orders) = std::sync::mpsc::channel::<Vec<u8>>();
        let write_thread = std::thread::Builder::new()
            .name("sshrust-serial-write".into())
            .spawn(move || {
                // Se termine quand la liaison est détruite (canal fermé).
                for bytes in orders {
                    if writer
                        .write_all(&bytes)
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        // La lecture signale la perte de la liaison.
                        break;
                    }
                }
            })
            .map_err(|e| serial(e.into()))?;

        Ok(Self {
            events,
            writes: Some(writes),
            stop,
            threads: vec![read_thread, write_thread],
        })
    }

    /// Ferme la liaison et attend ses deux fils (au plus le délai de lecture, plus les
    /// écritures en attente, chacune bornée par le même délai) : au retour, le port est
    /// rendu et peut être rouvert. Bloquant : appeler dans `spawn_blocking`.
    pub fn close(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.writes = None;
        for thread in std::mem::take(&mut self.threads) {
            let _ = thread.join();
        }
    }

    /// Prochain événement ; `None` une fois le fil de lecture arrêté.
    pub async fn next(&mut self) -> Option<SerialEvent> {
        self.events.recv().await
    }

    /// Événement déjà arrivé, sans attendre (regroupement des sorties, étape 26).
    pub fn try_next(&mut self) -> Option<SerialEvent> {
        self.events.try_recv().ok()
    }

    /// Envoie des octets (sans attendre : le fil d'écriture suit au débit de la ligne).
    pub fn write(&self, bytes: &[u8]) {
        if let Some(writes) = &self.writes {
            let _ = writes.send(bytes.to_vec());
        }
    }
}

impl Drop for SerialLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_summary_validity_and_file_format() {
        let default = SerialSettings::default();
        assert_eq!(default.summary(), "9600 8N1");
        assert!(default.is_valid());
        let odd = SerialSettings {
            baud: 115_200,
            data_bits: 7,
            parity: Parity::Even,
            stop_bits: 2,
            flow: FlowControl::Hardware,
        };
        assert_eq!(odd.summary(), "115200 7E2");
        let toml = toml::to_string(&odd).unwrap();
        assert_eq!(toml::from_str::<SerialSettings>(&toml).unwrap(), odd);
        // Champs absents : valeurs par défaut ; valeurs impossibles : refusées à l'ouverture.
        assert_eq!(toml::from_str::<SerialSettings>("").unwrap(), default);
        for bad in [
            SerialSettings {
                data_bits: 9,
                ..default
            },
            SerialSettings {
                stop_bits: 3,
                ..default
            },
            SerialSettings { baud: 0, ..default },
        ] {
            assert!(!bad.is_valid());
            assert!(matches!(
                SerialLink::open("/dev/null", &bad),
                Err(Error::Serial { .. })
            ));
        }
    }

    #[test]
    fn a_missing_port_is_a_clear_error() {
        let Err(Error::Serial { port, .. }) =
            SerialLink::open("/dev/sshrust-port-absent", &SerialSettings::default())
        else {
            panic!("erreur attendue");
        };
        assert_eq!(port, "/dev/sshrust-port-absent");
    }

    /// Port série virtuel (paire de pseudo-terminaux) : échange dans les deux sens.
    /// Linux seulement : sous macOS, `serialport` règle le débit par l'ioctl `IOSSIOSPEED`,
    /// qui échoue sur un pseudo-terminal (`ENOTTY`, noté dans ses sources) ; un vrai
    /// adaptateur n'est pas concerné.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_virtual_port_exchanges_both_ways() {
        use serialport::{SerialPort, TTYPort};

        let (mut master, slave) = TTYPort::pair().expect("paire de pseudo-terminaux");
        let path = slave.name().expect("nom du port");
        // `serialport` ouvre en exclusif : le côté « équipement » est rendu avant l'ouverture.
        drop(slave);
        let mut link = SerialLink::open(&path, &SerialSettings::default()).expect("ouverture");
        master.set_timeout(Duration::from_secs(5)).unwrap();

        link.write(b"show version\r");
        let mut got = Vec::new();
        let mut buffer = [0u8; 64];
        while !got.ends_with(b"\r") {
            let n = master.read(&mut buffer).expect("lecture côté équipement");
            got.extend_from_slice(&buffer[..n]);
        }
        assert_eq!(got, b"show version\r");

        master.write_all(b"Switch uptime is 3 days\r\n").unwrap();
        let mut received = Vec::new();
        while !received.ends_with(b"\r\n") {
            match tokio::time::timeout(Duration::from_secs(5), link.next()).await {
                Ok(Some(SerialEvent::Data(bytes))) => received.extend(bytes),
                other => panic!("données attendues : {other:?}"),
            }
        }
        assert_eq!(received, b"Switch uptime is 3 days\r\n");
    }
}
