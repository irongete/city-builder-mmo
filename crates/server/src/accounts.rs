//! Player accounts: a name and a secret key that the browser keeps to log back
//! in. Each city has at most one owner, and only the owner can build in it;
//! everyone else just watches.
//!
//! There are no passwords yet: the key is a random 128-bit number known only to
//! the browser that created the account (and this server). It is saved with the world.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Cities a player can run at once.
pub const MAX_CITIES: usize = 1;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Player {
    pub name: String,
    pub token: String,
    pub cities: Vec<u32>,
    /// Game time when the account was created and when it last logged in (for abandonment).
    pub created: u32,
    pub last_seen: u32,
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Accounts {
    pub players: Vec<Player>,
    /// Owner of each city (index into `players`).
    #[serde(skip)]
    owner: HashMap<u32, usize>,
    #[serde(skip)]
    by_token: HashMap<String, usize>,
}

impl Accounts {
    pub fn from_bytes(b: &[u8]) -> Result<Accounts, String> {
        let mut a: Accounts =
            postcard::from_bytes(b).map_err(|e| format!("invalid accounts: {e}"))?;
        a.reindex();
        Ok(a)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        postcard::to_allocvec(self).expect("serialize accounts")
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

    /// Name of a city's owner (empty if it has none).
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
            return Err("Your name must be between 3 and 20 characters long".into());
        }
        if !name
            .chars()
            .all(|c| c.is_alphanumeric() || c == ' ' || c == '-' || c == '_')
        {
            return Err("Your name can only contain letters, numbers, spaces, - and _".into());
        }
        let low = name.to_lowercase();
        if self.players.iter().any(|p| p.name.to_lowercase() == low) {
            return Err(format!("There is already a player called {name}"));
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

    /// Can this player claim (or found) another city?
    pub fn can_take(&self, id: usize) -> Result<(), String> {
        if self.players[id].cities.len() >= MAX_CITIES {
            return Err("You already run a city".into());
        }
        Ok(())
    }

    pub fn give(&mut self, id: usize, hex: u32) {
        debug_assert!(!self.owner.contains_key(&hex));
        self.players[id].cities.push(hex);
        self.owner.insert(hex, id);
    }

    /// The player did something (logged in, gave an order): still active.
    pub fn touch(&mut self, id: usize, now: u32) {
        self.players[id].last_seen = now;
    }

    /// Cities whose owner has not shown up for more than `limit` game seconds.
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

    /// The city no longer has an owner (it was abandoned): the player can found another.
    pub fn take_away(&mut self, hex: u32) {
        if let Some(i) = self.owner.remove(&hex) {
            self.players[i].cities.retain(|&c| c != hex);
        }
    }

    /// Checks that `player` runs `hex`.
    pub fn check_owner(&self, player: Option<usize>, hex: u32) -> Result<(), String> {
        match (player, self.owner(hex)) {
            (_, None) => Err("This city has no owner: claim it to build here".into()),
            (None, Some(_)) => Err("Enter your name to build".into()),
            (Some(p), Some(o)) if p == o => Ok(()),
            (Some(_), Some(o)) => Err(format!(
                "This city belongs to {}: you can only look",
                self.players[o].name
            )),
        }
    }
}

/// Random 128-bit key in hexadecimal.
fn new_token() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| format!("no random numbers: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_login_and_ownership() {
        let mut a = Accounts::default();
        let ana = a.register("Ana", 10).unwrap();
        assert!(a.register("ana", 11).is_err(), "repeated name");
        assert!(a.register("x", 11).is_err(), "short name");
        assert!(a.register("<b>hello</b>", 11).is_err(), "odd characters");
        let bea = a.register("Bea García", 12).unwrap();
        a.give(ana, 0);
        assert!(a.can_take(ana).is_err());
        assert!(a.check_owner(Some(ana), 0).is_ok());
        assert!(a.check_owner(Some(bea), 0).is_err());
        assert!(a.check_owner(None, 0).is_err());
        assert!(a.check_owner(Some(bea), 1).is_err());
        // Saving and loading keeps keys and owners.
        let token = a.player(ana).token.clone();
        let mut b = Accounts::from_bytes(&a.to_bytes()).unwrap();
        assert_eq!(b.login(&token, 50), Some(ana));
        assert_eq!(b.player(ana).last_seen, 50);
        assert_eq!(b.owner_name(0), "Ana");
        assert_eq!(b.owner_name(1), "");
        assert_eq!(b.login("nothing", 50), None);
        // Abandonment: Ana does not show up for 100 s; her city loses its owner and she can found another.
        assert_eq!(b.inactive(120, 100), Vec::<u32>::new());
        assert_eq!(b.inactive(151, 100), vec![0]);
        b.take_away(0);
        assert_eq!(b.owner_name(0), "");
        assert!(b.can_take(ana).is_ok());
    }
}
