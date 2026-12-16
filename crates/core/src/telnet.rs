//! Telnet (étape 24) : connexion TCP NON chiffrée et négociation minimale.
//!
//! RFC 854 (commandes `IAC`, octet 255 doublé dans les données, Entrée = `CR NUL`), RFC 1073
//! (taille de fenêtre, NAWS) et RFC 1091 (type de terminal). Les seules options acceptées :
//! côté serveur ECHO et SUPPRESS-GO-AHEAD ; côté client NAWS, TERMINAL-TYPE et
//! SUPPRESS-GO-AHEAD. Tout le reste est refusé, et on ne répond qu'à un CHANGEMENT d'état
//! (pas de boucle de négociation, RFC 1143 simplifiée).

use tokio::net::TcpStream;

use crate::{CONNECT_TIMEOUT, Error, Result};

/// Port Telnet par défaut.
pub const DEFAULT_PORT: u16 = 23;

/// Type de terminal annoncé (même terminal que pour SSH).
pub const TERMINAL_TYPE: &[u8] = b"XTERM-256COLOR";

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;

const ECHO: u8 = 1;
const SGA: u8 = 3;
const TTYPE: u8 = 24;
const NAWS: u8 = 31;

const TTYPE_IS: u8 = 0;
const TTYPE_SEND: u8 = 1;

/// Taille maximale d'une sous-négociation gardée (le reste est ignoré).
const MAX_SB: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Data,
    /// Après un `CR` reçu : un `NUL` qui suit est retiré.
    Cr,
    Iac,
    /// `IAC WILL/WONT/DO/DONT` : attend l'option.
    Option(u8),
    Sb,
    SbIac,
}

/// Décodeur et encodeur Telnet d'une connexion (pur, sans entrée-sortie).
#[derive(Debug)]
pub struct Telnet {
    state: State,
    sb: Vec<u8>,
    /// Options activées chez le serveur (WILL acceptés) et chez nous (DO acceptés).
    remote: [bool; 256],
    local: [bool; 256],
    size: (u16, u16),
}

/// Ce qu'un paquet reçu donne : octets pour le terminal et réponses à renvoyer au serveur.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Received {
    pub data: Vec<u8>,
    pub replies: Vec<u8>,
}

impl Telnet {
    /// `cols` × `rows` : taille annoncée si le serveur demande NAWS.
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            state: State::Data,
            sb: Vec::new(),
            remote: [false; 256],
            local: [false; 256],
            size: (cols, rows),
        }
    }

    /// Le serveur fait l'écho (mot de passe : il ne l'affiche pas).
    pub fn server_echoes(&self) -> bool {
        self.remote[usize::from(ECHO)]
    }

    /// Décode des octets reçus du serveur.
    pub fn receive(&mut self, input: &[u8]) -> Received {
        let mut out = Received::default();
        for &byte in input {
            self.state = match (self.state, byte) {
                (State::Data | State::Cr, IAC) => State::Iac,
                (State::Cr, 0) => State::Data,
                (State::Data | State::Cr, b'\r') => {
                    out.data.push(byte);
                    State::Cr
                }
                (State::Data | State::Cr, _) => {
                    out.data.push(byte);
                    State::Data
                }
                (State::Iac, IAC) => {
                    out.data.push(IAC);
                    State::Data
                }
                (State::Iac, WILL | WONT | DO | DONT) => State::Option(byte),
                (State::Iac, SB) => {
                    self.sb.clear();
                    State::Sb
                }
                // NOP, GA, AYT… : ignorés.
                (State::Iac, _) => State::Data,
                (State::Option(verb), option) => {
                    self.negotiate(verb, option, &mut out.replies);
                    State::Data
                }
                (State::Sb, IAC) => State::SbIac,
                (State::Sb, _) => {
                    if self.sb.len() < MAX_SB {
                        self.sb.push(byte);
                    }
                    State::Sb
                }
                (State::SbIac, SE) => {
                    self.subnegotiation(&mut out.replies);
                    State::Data
                }
                (State::SbIac, IAC) => {
                    if self.sb.len() < MAX_SB {
                        self.sb.push(IAC);
                    }
                    State::Sb
                }
                // `IAC` suivi d'autre chose dans une sous-négociation : erreur du serveur,
                // la sous-négociation est abandonnée.
                (State::SbIac, _) => State::Data,
            };
        }
        out
    }

    fn negotiate(&mut self, verb: u8, option: u8, replies: &mut Vec<u8>) {
        let i = usize::from(option);
        match verb {
            WILL => {
                let accept = matches!(option, ECHO | SGA);
                if accept && !self.remote[i] {
                    self.remote[i] = true;
                    replies.extend([IAC, DO, option]);
                } else if !accept {
                    replies.extend([IAC, DONT, option]);
                }
            }
            WONT => {
                if self.remote[i] {
                    self.remote[i] = false;
                    replies.extend([IAC, DONT, option]);
                }
            }
            DO => {
                let accept = matches!(option, NAWS | TTYPE | SGA);
                if accept && !self.local[i] {
                    self.local[i] = true;
                    replies.extend([IAC, WILL, option]);
                    if option == NAWS {
                        replies.extend(self.naws());
                    }
                } else if accept && option == NAWS {
                    // Redemandé : la taille actuelle, sans réannoncer l'option.
                    replies.extend(self.naws());
                } else if !accept {
                    replies.extend([IAC, WONT, option]);
                }
            }
            DONT => {
                if self.local[i] {
                    self.local[i] = false;
                    replies.extend([IAC, WONT, option]);
                }
            }
            _ => {}
        }
    }

    fn subnegotiation(&mut self, replies: &mut Vec<u8>) {
        if self.sb.as_slice() == [TTYPE, TTYPE_SEND] && self.local[usize::from(TTYPE)] {
            replies.extend([IAC, SB, TTYPE, TTYPE_IS]);
            replies.extend(TERMINAL_TYPE);
            replies.extend([IAC, SE]);
        }
    }

    /// `IAC SB NAWS largeur hauteur IAC SE` (octet 255 doublé).
    fn naws(&self) -> Vec<u8> {
        let (cols, rows) = self.size;
        let mut out = vec![IAC, SB, NAWS];
        for byte in cols.to_be_bytes().into_iter().chain(rows.to_be_bytes()) {
            out.push(byte);
            if byte == IAC {
                out.push(IAC);
            }
        }
        out.extend([IAC, SE]);
        out
    }

    /// Nouvelle taille ; octets à envoyer si le serveur a accepté NAWS.
    pub fn resize(&mut self, cols: u16, rows: u16) -> Vec<u8> {
        self.size = (cols, rows);
        if self.local[usize::from(NAWS)] {
            self.naws()
        } else {
            Vec::new()
        }
    }

    /// Encode des octets tapés : `IAC` doublé, `CR` seul suivi de `NUL` (RFC 854).
    pub fn send(&self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 4);
        for (i, &byte) in data.iter().enumerate() {
            out.push(byte);
            match byte {
                IAC => out.push(IAC),
                b'\r' if data.get(i + 1) != Some(&b'\n') => out.push(0),
                _ => {}
            }
        }
        out
    }
}

/// Ouvre la connexion TCP (délai [`CONNECT_TIMEOUT`]). Rien n'est chiffré.
pub async fn connect(host: &str, port: u16) -> Result<TcpStream> {
    let addr = format!("{host}:{port}");
    match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port))).await {
        Err(_) => Err(Error::Timeout { addr }),
        Ok(Err(source)) => Err(Error::Connect { addr, source }),
        Ok(Ok(stream)) => {
            let _ = stream.set_nodelay(true);
            Ok(stream)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_negotiated_once_and_unknown_ones_refused() {
        let mut t = Telnet::new(80, 24);
        // Ce que busybox telnetd envoie à la connexion.
        let got = t.receive(&[
            IAC, DO, ECHO, IAC, DO, NAWS, IAC, WILL, ECHO, IAC, WILL, SGA, b'h', b'i',
        ]);
        assert_eq!(got.data, b"hi");
        assert_eq!(
            got.replies,
            [
                vec![IAC, WONT, ECHO],
                vec![IAC, WILL, NAWS, IAC, SB, NAWS, 0, 80, 0, 24, IAC, SE],
                vec![IAC, DO, ECHO],
                vec![IAC, DO, SGA],
            ]
            .concat()
        );
        assert!(t.server_echoes());
        // Même demande répétée : pas de nouvelle réponse (pas de boucle).
        assert!(t.receive(&[IAC, WILL, ECHO, IAC, WILL, SGA]).replies.is_empty());
        // Option inconnue (LINEMODE, 34) refusée dans les deux sens.
        assert_eq!(
            t.receive(&[IAC, DO, 34, IAC, WILL, 34]).replies,
            [IAC, WONT, 34, IAC, DONT, 34]
        );
        // Le serveur arrête l'écho : on confirme une fois.
        assert_eq!(t.receive(&[IAC, WONT, ECHO]).replies, [IAC, DONT, ECHO]);
        assert!(!t.server_echoes());
    }

    #[test]
    fn data_bytes_are_unescaped_and_cr_nul_becomes_cr() {
        let mut t = Telnet::new(80, 24);
        // 255 doublé, CR NUL, commande coupée entre deux paquets.
        let mut got = t.receive(&[b'a', IAC, IAC, b'\r', 0, b'b', IAC]);
        got.data.extend(t.receive(&[241, b'c', b'\r', b'\n']).data);
        assert_eq!(got.data, [b'a', IAC, b'\r', b'b', b'c', b'\r', b'\n']);
    }

    #[test]
    fn terminal_type_and_window_size() {
        let mut t = Telnet::new(300, 255);
        let mut got = t.receive(&[IAC, DO, TTYPE]);
        assert_eq!(got.replies, [IAC, WILL, TTYPE]);
        got = t.receive(&[IAC, SB, TTYPE, TTYPE_SEND, IAC, SE]);
        assert_eq!(
            got.replies,
            [&[IAC, SB, TTYPE, TTYPE_IS][..], TERMINAL_TYPE, &[IAC, SE]].concat()
        );
        // NAWS pas encore accepté : rien à envoyer.
        assert!(t.resize(100, 30).is_empty());
        t.receive(&[IAC, DO, NAWS]);
        // 255 dans la taille : doublé.
        assert_eq!(
            t.resize(255, 40),
            [IAC, SB, NAWS, 0, IAC, IAC, 0, 40, IAC, SE]
        );
        // Sous-négociation énorme ou mal fermée : ignorée sans planter.
        let mut junk = vec![IAC, SB, 99];
        junk.extend(std::iter::repeat_n(7, 5000));
        junk.extend([IAC, SE, b'x']);
        assert_eq!(t.receive(&junk).data, b"x");
    }

    #[test]
    fn typed_bytes_are_escaped() {
        let t = Telnet::new(80, 24);
        assert_eq!(t.send(b"ls\r"), b"ls\r\0");
        assert_eq!(t.send(b"a\r\nb"), b"a\r\nb");
        assert_eq!(t.send(&[1, IAC, 2]), [1, IAC, IAC, 2]);
    }
}
