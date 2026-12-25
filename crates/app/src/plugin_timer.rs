//! Minuteries des plugins (API 0.5) : un rappel unique, pour relire une page affichée.
//! Un plugin dont ni la page ni la fenêtre n'est à l'écran n'est pas réveillé : sa minuterie
//! échue attend le retour de l'utilisateur.

use std::time::{Duration, Instant};

use sshrust_plugin::api::Event;

use crate::app::App;
use crate::plugins::Run;

/// Minuteries en attente au plus, par plugin.
const MAX_TIMERS: usize = 8;
/// Longueur maximale d'un identifiant.
const MAX_ID: usize = 128;

impl Run {
    /// Pose une minuterie ; le même `id` remplace la précédente. `Err` = raison du refus,
    /// en anglais, pour l'auteur du plugin.
    fn set_timer(&mut self, id: String, seconds: u32, now: Instant) -> Result<(), &'static str> {
        if id.is_empty() || id.len() > MAX_ID {
            return Err("invalid timer id");
        }
        self.timers.retain(|(own, _)| *own != id);
        if self.timers.len() >= MAX_TIMERS {
            return Err("too many timers");
        }
        let delay = Duration::from_secs(u64::from(seconds.clamp(1, 3600)));
        self.timers.push((id, now + delay));
        Ok(())
    }

    /// Retire et renvoie les minuteries échues.
    fn due_timers(&mut self, now: Instant) -> Vec<String> {
        let (due, waiting) = std::mem::take(&mut self.timers)
            .into_iter()
            .partition(|(_, at)| *at <= now);
        self.timers = waiting;
        let due: Vec<(String, Instant)> = due;
        due.into_iter().map(|(id, _)| id).collect()
    }
}

impl App {
    pub(crate) fn plugin_timer(&mut self, index: usize, id: String, seconds: u32) {
        let Some(run) = self
            .plugins
            .entries
            .get_mut(index)
            .and_then(|e| e.run.as_mut())
        else {
            return;
        };
        if let Err(reason) = run.set_timer(id, seconds, Instant::now()) {
            self.plugins.send_event(
                index,
                Event::Refused {
                    request: "timer".into(),
                    reason: reason.into(),
                },
            );
        }
    }

    /// Une minuterie d'un plugin affiché attend : l'horloge doit tourner.
    pub(crate) fn plugin_timers_pending(&self) -> bool {
        // Écran verrouillé : rien n’est relu derrière.
        self.lock_screen.is_none()
            && self.plugins.entries.iter().enumerate().any(|(index, e)| {
                e.run.as_ref().is_some_and(|run| !run.timers.is_empty()) && self.plugin_shown(index)
            })
    }

    pub(crate) fn plugin_timer_tick(&mut self, now: Instant) {
        for index in 0..self.plugins.entries.len() {
            if !self.plugin_shown(index) {
                continue;
            }
            let due = self.plugins.entries[index]
                .run
                .as_mut()
                .map(|run| run.due_timers(now))
                .unwrap_or_default();
            for id in due {
                self.plugins.send_event(index, Event::Timer { id });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_fires_once_is_replaced_and_bounded() {
        let mut run = Run::default();
        let now = Instant::now();
        let after = |seconds| now + Duration::from_secs(seconds);
        run.set_timer("a".into(), 5, now).unwrap();
        run.set_timer("a".into(), 10, now).unwrap();
        assert!(run.due_timers(after(6)).is_empty(), "remplacée");
        assert_eq!(run.due_timers(after(10)), ["a"]);
        assert!(run.due_timers(after(60)).is_empty(), "une seule fois");
        // 0 seconde = 1 seconde : pas de boucle serrée.
        run.set_timer("b".into(), 0, now).unwrap();
        assert!(run.due_timers(now).is_empty());
        for i in 0..7 {
            run.set_timer(i.to_string(), 5, now).unwrap();
        }
        assert!(run.set_timer("trop".into(), 5, now).is_err());
        assert!(run.set_timer("b".into(), 5, now).is_ok(), "remplacer passe");
        assert!(run.set_timer(String::new(), 5, now).is_err());
        assert!(run.set_timer("x".repeat(129), 5, now).is_err());
    }
}
