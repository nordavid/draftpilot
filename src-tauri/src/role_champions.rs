//! Champions per role as in the client's champ select tabs (basis for "Random").
//! The client ships them as play rates inside a small script of its own; the LCU doesn't
//! expose them. Source: CommunityDragon's public copy of that script. Synced on every start
//! and cached in role-champions.json. Nothing available: the engine falls back to Riot's
//! broader recommended positions from the LCU.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::Duration;

use serde_json::Value;

use crate::log::Logger;
use crate::model::Role;

const URL: &str = "https://raw.communitydragon.org/latest/plugins/rcp-fe-lol-champion-statistics/global/default/rcp-fe-lol-champion-statistics.js";
const TABS: [&str; 5] = ["TOP", "JUNGLE", "MIDDLE", "BOTTOM", "SUPPORT"];

/// Tab name -> champion IDs.
type Tabs = BTreeMap<String, BTreeSet<i64>>;

pub struct RoleChampions {
    tabs: RwLock<Option<Tabs>>,
    path: PathBuf,
    log: Logger,
}

impl RoleChampions {
    pub fn new(dir: PathBuf, log: Logger) -> RoleChampions {
        let path = dir.join("role-champions.json");
        let cached = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Tabs>(&text).ok())
            .filter(is_complete);
        RoleChampions { tabs: RwLock::new(cached), path, log }
    }

    /// Champions of the role's tab. None = no data.
    pub fn get(&self, role: Role) -> Option<BTreeSet<i64>> {
        self.tabs.read().unwrap().as_ref()?.get(role.tab()?).cloned()
    }

    /// Sync with the current patch (on error the cached lists stay).
    pub async fn refresh(&self) {
        match download().await {
            Ok(tabs) => {
                if self.tabs.read().unwrap().as_ref() == Some(&tabs) {
                    return;
                }
                if let Some(dir) = self.path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Ok(text) = serde_json::to_string(&tabs) {
                    let _ = std::fs::write(&self.path, text); // the cache is optional
                }
                let counts: Vec<String> = tabs.iter().map(|(tab, ids)| format!("{tab} {}", ids.len())).collect();
                self.log.info(format!("Role lists updated ({}).", counts.join(", ")));
                *self.tabs.write().unwrap() = Some(tabs);
            }
            Err(err) => {
                let instead = if self.tabs.read().unwrap().is_some() { "cached lists" } else { "Riot's broader list" };
                self.log.warn(format!("Role lists unavailable ({err}) - Random uses {instead}."));
            }
        }
    }
}

async fn download() -> Result<Tabs, String> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let res = http.get(URL).send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }
    parse(&res.text().await.map_err(|e| e.to_string())?).ok_or_else(|| "unknown format".into())
}

/// Finds the play rates in the script: `JSON.parse('{"SUPPORT":{"12":0.03238,...},...}')`.
fn parse(script: &str) -> Option<Tabs> {
    script.split("JSON.parse('").skip(1).find_map(|rest| {
        let data: Value = serde_json::from_str(rest.split_once("')")?.0).ok()?;
        let tabs: Tabs = TABS
            .iter()
            .filter_map(|tab| {
                let ids = data.get(tab)?.as_object()?.keys().filter_map(|id| id.parse().ok()).collect();
                Some((tab.to_string(), ids))
            })
            .collect();
        is_complete(&tabs).then_some(tabs)
    })
}

/// Every role needs champions, otherwise the data isn't what we expect.
fn is_complete(tabs: &Tabs) -> bool {
    TABS.iter().all(|tab| tabs.get(*tab).is_some_and(|ids| !ids.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::LogHub;

    const SCRIPT: &str = r#"x={60001:["MIDDLE"]}},O=>{O.exports=JSON.parse('{"other":1}')},O=>{O.exports=JSON.parse('{"SUPPORT":{"12":0.03,"40":0.02},"JUNGLE":{"64":0.07},"MIDDLE":{"103":0.05},"TOP":{"122":0.04},"BOTTOM":{"145":0.1}}')}"#;

    #[test]
    fn parses_the_client_script() {
        let tabs = parse(SCRIPT).unwrap();
        assert_eq!(tabs["SUPPORT"], BTreeSet::from([12, 40]));
        assert_eq!(tabs["JUNGLE"], BTreeSet::from([64]));
    }

    #[test]
    fn rejects_unknown_or_incomplete_data() {
        assert!(parse("<html>Not found</html>").is_none());
        assert!(parse(&SCRIPT.replace(r#""TOP":{"122":0.04}"#, r#""TOP":{}"#)).is_none());
        assert!(parse(&SCRIPT.replace("JUNGLE", "JGL")).is_none());
    }

    #[test]
    fn broken_cache_counts_as_no_data() {
        let dir = std::env::temp_dir().join(format!("draftpilot-roles-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let load = |text: &str| {
            std::fs::write(dir.join("role-champions.json"), text).unwrap();
            RoleChampions::new(dir.clone(), Logger::new(&LogHub::new(), "test"))
        };
        assert!(load(r#"{"TOP":[1]}"#).get(Role::Top).is_none());
        let good = load(&serde_json::to_string(&parse(SCRIPT).unwrap()).unwrap());
        assert_eq!(good.get(Role::Utility), Some(BTreeSet::from([12, 40])));
        assert!(good.get(Role::None).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real download: `cargo test live_role_lists -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "needs internet"]
    async fn live_role_lists() {
        let tabs = download().await.unwrap();
        for (tab, ids) in &tabs {
            println!("{tab}: {}", ids.len());
            assert!(ids.len() > 15);
        }
    }
}
