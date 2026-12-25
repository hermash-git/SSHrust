//! Exécution d'un plugin dans `wasmi` : module sans import, limites de mémoire et de calcul,
//! un événement JSON en entrée, une réponse JSON vérifiée en sortie.

use sshrust_plugin_api::{API_NUMBER, Event, Response};
use wasmi::{
    Config, Engine, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    TrapCode, TypedFunc,
};

/// Taille maximale du fichier `.wasm`.
pub const MAX_MODULE: usize = 32 * 1024 * 1024;
/// Mémoire maximale d'un plugin.
pub const MAX_MEMORY: usize = 64 * 1024 * 1024;
/// Taille maximale d'un message (événement ou réponse).
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;
/// Éléments d'une page au plus, et profondeur maximale.
pub const MAX_VIEW_NODES: usize = 5_000;
pub const MAX_VIEW_DEPTH: usize = 32;
/// Plus long texte d'une page (octets).
pub const MAX_TEXT: usize = 64 * 1024;
/// Demandes par réponse au plus.
pub const MAX_REQUESTS: usize = 64;
/// Caractères d'une pastille de section (API 0.4).
pub const MAX_BADGE: usize = 24;
/// Calcul permis pour un événement (unités de `wasmi`, ~ une par instruction) : ~1 s au
/// plus sur un Raspberry Pi 5 en version optimisée (mesuré par le test
/// `an_endless_loop_is_stopped`).
pub const FUEL_PER_EVENT: u64 = 300_000_000;

/// Module refusé au chargement.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    #[error("the module is too large ({0} bytes)")]
    TooLarge(usize),
    #[error("invalid WebAssembly module: {0}")]
    Invalid(String),
    #[error("the module imports {0}: plugins may not import anything")]
    Imports(String),
    #[error("missing or wrong export: {0}")]
    Export(&'static str),
    #[error("the module speaks plugin API {found}, this SSHRUST speaks {supported}")]
    Api { found: i32, supported: i32 },
    #[error("the module could not start: {0}")]
    Start(String),
}

/// Événement qui n'a pas abouti. Le plugin est alors ARRÊTÉ (son état n'est plus sûr).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    #[error("the plugin took too long")]
    TooLong,
    #[error("the plugin used too much memory")]
    TooMuchMemory,
    #[error("the plugin crashed: {0}")]
    Crashed(String),
    #[error("the plugin sent an invalid response: {0}")]
    BadResponse(String),
    #[error("the plugin is stopped")]
    Stopped,
}

struct State {
    limits: StoreLimits,
}

/// Plugin chargé, prêt à recevoir des événements.
pub struct Plugin {
    store: Store<State>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    handle: TypedFunc<(i32, i32), i64>,
    fuel: u64,
    stopped: bool,
}

fn engine() -> Engine {
    let mut config = Config::default();
    config.consume_fuel(true);
    // Rien ne s'exécute à l'instanciation : tout calcul passe par un événement compté.
    config.allow_start_fn(false);
    // Propositions inutiles ici : refusées dès la validation (SIMD et mémoire 64 bits ne sont
    // pas compilés du tout : fonctions `simd` et `memory64` de wasmi absentes).
    config.wasm_multi_memory(false);
    config.wasm_custom_page_sizes(false);
    Engine::new(&config)
}

impl Plugin {
    /// Charge un module : aucun import, les quatre exports du protocole, la bonne version.
    pub fn load(wasm: &[u8]) -> Result<Self, LoadError> {
        Self::load_with_fuel(wasm, FUEL_PER_EVENT)
    }

    /// Comme [`Plugin::load`], avec un autre calcul permis par événement (tests).
    pub fn load_with_fuel(wasm: &[u8], fuel: u64) -> Result<Self, LoadError> {
        if wasm.len() > MAX_MODULE {
            return Err(LoadError::TooLarge(wasm.len()));
        }
        let engine = engine();
        let module = Module::new(&engine, wasm).map_err(|e| LoadError::Invalid(e.to_string()))?;
        let imports: Vec<String> = module
            .imports()
            .map(|i| format!("{}.{}", i.module(), i.name()))
            .collect();
        if !imports.is_empty() {
            return Err(LoadError::Imports(imports.join(", ")));
        }
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_MEMORY)
            .memories(1)
            .tables(1)
            .table_elements(100_000)
            .instances(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(&engine, State { limits });
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(fuel)
            .map_err(|e| LoadError::Start(e.to_string()))?;
        let instance: Instance = Linker::<State>::new(&engine)
            .instantiate_and_start(&mut store, &module)
            .map_err(|e| LoadError::Start(e.to_string()))?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or(LoadError::Export("memory"))?;
        let api: TypedFunc<(), i32> = instance
            .get_typed_func(&store, "sshrust_api")
            .map_err(|_| LoadError::Export("sshrust_api: () -> i32"))?;
        let alloc = instance
            .get_typed_func(&store, "sshrust_alloc")
            .map_err(|_| LoadError::Export("sshrust_alloc: (i32) -> i32"))?;
        let handle = instance
            .get_typed_func(&store, "sshrust_handle")
            .map_err(|_| LoadError::Export("sshrust_handle: (i32, i32) -> i64"))?;
        let found = api
            .call(&mut store, ())
            .map_err(|e| LoadError::Start(e.to_string()))?;
        if found != API_NUMBER {
            return Err(LoadError::Api {
                found,
                supported: API_NUMBER,
            });
        }
        Ok(Self {
            store,
            memory,
            alloc,
            handle,
            fuel,
            stopped: false,
        })
    }

    /// Le plugin a été arrêté par une erreur.
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// Envoie un événement et renvoie la réponse vérifiée. Toute erreur arrête le plugin.
    pub fn handle(&mut self, event: &Event) -> Result<Response, RunError> {
        if self.stopped {
            return Err(RunError::Stopped);
        }
        let result = self.call(event);
        if result.is_err() {
            self.stopped = true;
        }
        result
    }

    fn call(&mut self, event: &Event) -> Result<Response, RunError> {
        let input = serde_json::to_vec(event).map_err(|e| RunError::Crashed(e.to_string()))?;
        if input.len() > MAX_MESSAGE {
            return Err(RunError::Crashed("event too large".into()));
        }
        self.store.set_fuel(self.fuel).map_err(trap)?;
        let len =
            i32::try_from(input.len()).map_err(|_| RunError::Crashed("event too large".into()))?;
        let ptr = self.alloc.call(&mut self.store, len).map_err(trap)?;
        self.memory
            .write(&mut self.store, offset(ptr)?, &input)
            .map_err(|_| RunError::Crashed("sshrust_alloc returned a bad address".into()))?;
        let packed = self
            .handle
            .call(&mut self.store, (ptr, len))
            .map_err(trap)?;
        // Adresse dans les 32 bits de poids fort, longueur dans ceux de poids faible.
        let out_ptr = (packed as u64 >> 32) as u32 as usize;
        let out_len = packed as u64 as u32 as usize;
        if out_len > MAX_MESSAGE {
            return Err(RunError::BadResponse(format!("{out_len} bytes")));
        }
        let mut output = vec![0; out_len];
        self.memory
            .read(&self.store, out_ptr, &mut output)
            .map_err(|_| RunError::BadResponse("address out of memory".into()))?;
        let response: Response =
            serde_json::from_slice(&output).map_err(|e| RunError::BadResponse(e.to_string()))?;
        check(&response)?;
        Ok(response)
    }
}

fn offset(ptr: i32) -> Result<usize, RunError> {
    usize::try_from(ptr)
        .map_err(|_| RunError::Crashed("sshrust_alloc returned a bad address".into()))
}

fn trap(error: wasmi::Error) -> RunError {
    match error.as_trap_code() {
        Some(TrapCode::OutOfFuel) => RunError::TooLong,
        Some(TrapCode::GrowthOperationLimited) => RunError::TooMuchMemory,
        _ => RunError::Crashed(error.to_string()),
    }
}

/// Limites de la réponse : taille de la page, longueur des textes, nombre de demandes.
fn check(response: &Response) -> Result<(), RunError> {
    if let Some(view) = &response.view {
        let (nodes, depth) = view.size();
        if nodes > MAX_VIEW_NODES {
            return Err(RunError::BadResponse(format!("page of {nodes} elements")));
        }
        if depth > MAX_VIEW_DEPTH {
            return Err(RunError::BadResponse(format!("page {depth} levels deep")));
        }
        if view.longest_text() > MAX_TEXT {
            return Err(RunError::BadResponse("text too long".into()));
        }
    }
    if let Some(badge) = &response.badge
        && badge.text.chars().count() > MAX_BADGE
    {
        return Err(RunError::BadResponse("badge too long".into()));
    }
    if response.requests.len() > MAX_REQUESTS {
        return Err(RunError::BadResponse(format!(
            "{} requests",
            response.requests.len()
        )));
    }
    Ok(())
}
