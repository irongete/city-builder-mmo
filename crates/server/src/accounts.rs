//! Cuentas de jugador: un nombre y una clave secreta que el navegador guarda para volver
//! a entrar. Cada ciudad tiene como mucho un dueño, y solo él puede construir en ella;
//! los demás la miran.
//!
//! Todavía no hay contraseñas: la clave es un número aleatorio de 128 bits que solo
//! conoce el navegador que creó la cuenta (y este servidor). Se guarda con el mundo.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Ciudades que puede gobernar un jugador a la vez.
pub const MAX_CITIES: usize = 1;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Player {
    pub name: String,
    pub token: String,
    pub cities: Vec<u32>,
    /// Tiempo de juego al crear la cuenta y la última vez que entró (para el abandono).
    pub created: u32,
    pub last_seen: u32,
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Accounts {
    pub players: Vec<Player>,
    /// Dueño de cada ciudad (índice en `players`).
    #[serde(skip)]
    owner: HashMap<u32, usize>,
    #[serde(skip)]
    by_token: HashMap<String, usize>,
}

impl Accounts {
    pub fn from_bytes(b: &[u8]) -> Result<Accounts, String> {
        let mut a: Accounts =
            postcard::from_bytes(b).map_err(|e| format!("cuentas no válidas: {e}"))?;
        a.reindex();
        Ok(a)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        postcard::to_allocvec(self).expect("serializar cuentas")
    }

    fn reindex(&mut self) {
        self.owner.clear();
        self.by_token.clear();
        for (i, p) in self.players.iter().enumerate() {
            self.by_token.insert(p.token.clone(), i);
            for &c in &p.cities {
                self.owner.insert(c, i);
            }
        }
    }

    pub fn player(&self, id: usize) -> &Player {
        &self.players[id]
    }

    /// Nombre del dueño de una ciudad (vacío si no tiene).
    pub fn owner_name(&self, hex: u32) -> String {
        self.owner
            .get(&hex)
            .map(|&i| self.players[i].name.clone())
            .unwrap_or_default()
    }

    pub fn owner(&self, hex: u32) -> Option<usize> {
        self.owner.get(&hex).copied()
    }

    pub fn register(&mut self, name: &str, now: u32) -> Result<usize, String> {
        let name = name.trim();
        let n = name.chars().count();
        if !(3..=20).contains(&n) {
            return Err("El nombre debe tener entre 3 y 20 letras".into());
        }
        if !name
            .chars()
            .all(|c| c.is_alphanumeric() || c == ' ' || c == '-' || c == '_')
        {
            return Err("El nombre solo puede llevar letras, números, espacios, - y _".into());
        }
        let low = name.to_lowercase();
        if self.players.iter().any(|p| p.name.to_lowercase() == low) {
            return Err(format!("Ya hay un jugador que se llama {name}"));
        }
        let token = new_token()?;
        self.players.push(Player {
            name: name.to_string(),
            token: token.clone(),
            cities: Vec::new(),
            created: now,
            last_seen: now,
        });
        let id = self.players.len() - 1;
        self.by_token.insert(token, id);
        Ok(id)
    }

    pub fn login(&mut self, token: &str, now: u32) -> Option<usize> {
        let id = *self.by_token.get(token)?;
        self.players[id].last_seen = now;
        Some(id)
    }

    /// ¿Puede este jugador quedarse (o fundar) otra ciudad?
    pub fn can_take(&self, id: usize) -> Result<(), String> {
        if self.players[id].cities.len() >= MAX_CITIES {
            return Err("Ya gobiernas una ciudad".into());
        }
        Ok(())
    }

    pub fn give(&mut self, id: usize, hex: u32) {
        debug_assert!(!self.owner.contains_key(&hex));
        self.players[id].cities.push(hex);
        self.owner.insert(hex, id);
    }

    /// El jugador ha hecho algo (entrar, dar una orden): sigue activo.
    pub fn touch(&mut self, id: usize, now: u32) {
        self.players[id].last_seen = now;
    }

    /// Ciudades cuyo dueño lleva más de `limit` segundos de juego sin aparecer.
    pub fn inactive(&self, now: u32, limit: u32) -> Vec<u32> {
        let mut v: Vec<u32> = self
            .players
            .iter()
            .filter(|p| now.saturating_sub(p.last_seen) > limit)
            .flat_map(|p| p.cities.iter().copied())
            .collect();
        v.sort_unstable();
        v
    }

    /// La ciudad deja de tener dueño (se ha abandonado): el jugador puede fundar otra.
    pub fn take_away(&mut self, hex: u32) {
        if let Some(i) = self.owner.remove(&hex) {
            self.players[i].cities.retain(|&c| c != hex);
        }
    }

    /// Comprueba que `player` gobierna `hex`.
    pub fn check_owner(&self, player: Option<usize>, hex: u32) -> Result<(), String> {
        match (player, self.owner(hex)) {
            (_, None) => Err("Esta ciudad no tiene dueño: quédatela para construir".into()),
            (None, Some(_)) => Err("Entra con tu nombre para construir".into()),
            (Some(p), Some(o)) if p == o => Ok(()),
            (Some(_), Some(o)) => Err(format!(
                "Esta ciudad es de {}: solo puedes mirar",
                self.players[o].name
            )),
        }
    }
}

/// Clave aleatoria de 128 bits en hexadecimal.
fn new_token() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| format!("sin números aleatorios: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_login_and_ownership() {
        let mut a = Accounts::default();
        let ana = a.register("Ana", 10).unwrap();
        assert!(a.register("ana", 11).is_err(), "nombre repetido");
        assert!(a.register("x", 11).is_err(), "nombre corto");
        assert!(a.register("<b>hola</b>", 11).is_err(), "caracteres raros");
        let bea = a.register("Bea García", 12).unwrap();
        a.give(ana, 0);
        assert!(a.can_take(ana).is_err());
        assert!(a.check_owner(Some(ana), 0).is_ok());
        assert!(a.check_owner(Some(bea), 0).is_err());
        assert!(a.check_owner(None, 0).is_err());
        assert!(a.check_owner(Some(bea), 1).is_err());
        // Guardar y cargar conserva claves y dueños.
        let token = a.player(ana).token.clone();
        let mut b = Accounts::from_bytes(&a.to_bytes()).unwrap();
        assert_eq!(b.login(&token, 50), Some(ana));
        assert_eq!(b.player(ana).last_seen, 50);
        assert_eq!(b.owner_name(0), "Ana");
        assert_eq!(b.owner_name(1), "");
        assert_eq!(b.login("nada", 50), None);
        // Abandono: Ana no aparece en 100 s; su ciudad queda sin dueño y puede fundar otra.
        assert_eq!(b.inactive(120, 100), Vec::<u32>::new());
        assert_eq!(b.inactive(151, 100), vec![0]);
        b.take_away(0);
        assert_eq!(b.owner_name(0), "");
        assert!(b.can_take(ana).is_ok());
    }
}
