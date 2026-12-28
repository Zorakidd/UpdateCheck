//! Firewall rules left behind by programs that are gone. A program allowed through the firewall keeps its rule
//! there when it is deleted, and whatever file comes to lie in its place later is let through as well.
//!
//! Only rules that allow a program and that this app could make again are offered, so removing them can be undone.
//! The rules of Windows itself, of Store apps and of services are left alone, and so are rules that block.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::changes::{self, Step};
use crate::elevated;
use crate::services::{self, Start};
use crate::system::{self, Hive};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{applog, machine, programs, sandbox};

/// Where Windows keeps the rules made on this PC: each is a value named after the rule's id. Anyone may read them.
const RULES: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";
/// What the sandbox's own list of rules is called: an object with each rule by its id.
const PRETENDED: &str = "firewall";

/// A rule that allows a program, with everything it says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Rule {
    name: String,
    about: String,
    group: String,
    /// As it is written, which may name a folder by a variable.
    program: String,
    outbound: bool,
    protocol: Option<u8>,
    local_ports: Vec<String>,
    remote_ports: Vec<String>,
    /// The networks it is for: 1 for a domain, 2 for private and 4 for public ones. 0 stands for all of them.
    networks: i32,
    /// Whether what comes through a router's tunnel is let in: 0 for no, 1 for yes, 2 if the program or 3 if
    /// the user says so.
    edge: i32,
}

impl Rule {
    /// The rule, if it is turned on, allows a program, and says nothing this app doesn't know how to say again.
    fn from_text(text: &str) -> Option<Rule> {
        let mut rule = Rule::default();
        let (mut active, mut allows, mut direction) = (false, false, false);
        let mut parts = text.split('|').filter(|part| !part.is_empty());
        parts.next().filter(|version| version.starts_with('v'))?;
        for part in parts {
            let (key, value) = part.split_once('=')?;
            match (key, value) {
                ("Action", "Allow") => allows = true,
                ("Active", "TRUE") => active = true,
                ("Dir", "In") => direction = true,
                ("Dir", "Out") => (direction, rule.outbound) = (true, true),
                ("Protocol", _) => rule.protocol = Some(value.parse().ok()?),
                ("Profile", "Domain") => rule.networks |= 1,
                ("Profile", "Private") => rule.networks |= 2,
                ("Profile", "Public") => rule.networks |= 4,
                ("LPort" | "LPort2_10", _) if is_ports(value) => rule.local_ports.push(value.to_owned()),
                ("RPort" | "RPort2_10", _) if is_ports(value) => rule.remote_ports.push(value.to_owned()),
                ("App", _) => value.clone_into(&mut rule.program),
                // One that starts with "@" is text from a file of Windows', as its own rules have.
                ("Name", _) if !value.starts_with('@') => value.clone_into(&mut rule.name),
                ("Desc", _) if !value.starts_with('@') => value.clone_into(&mut rule.about),
                ("EmbedCtxt", _) if !value.starts_with('@') => value.clone_into(&mut rule.group),
                ("Edge", "TRUE") => rule.edge = 1,
                ("Defer", "App") => rule.edge = 2,
                ("Defer", "User") => rule.edge = 3,
                _ => return None,
            }
        }
        (active && allows && direction && !rule.name.is_empty() && !rule.program.is_empty()).then_some(rule)
    }

    /// The properties to give a new rule, in the order Windows wants them: ports only fit a protocol already set.
    fn properties(&self) -> Value {
        let mut properties = json!({
            "Name": self.name,
            "ApplicationName": self.program,
            // 256 stands for any.
            "Protocol": self.protocol.map_or(256, i32::from),
            "Direction": if self.outbound { 2 } else { 1 },
            "Profiles": if self.networks == 0 { i32::MAX } else { self.networks },
            "Action": 1,
            "Enabled": true,
        });
        let mut add = |name: &str, value: Value| properties[name] = value;
        if !self.about.is_empty() {
            add("Description", json!(self.about));
        }
        if !self.group.is_empty() {
            add("Grouping", json!(self.group));
        }
        if !self.local_ports.is_empty() {
            add("LocalPorts", json!(self.local_ports.join(",")));
        }
        if !self.remote_ports.is_empty() {
            add("RemotePorts", json!(self.remote_ports.join(",")));
        }
        if self.edge != 0 {
            add("EdgeTraversalOptions", json!(self.edge));
        }
        properties
    }
}

/// Whether it is a port or a range of them.
fn is_ports(text: &str) -> bool {
    text.split('-').count() <= 2 && text.split('-').all(|port| port.parse::<u16>().is_ok())
}

/// The program a rule is for, if it is one that could have been deleted: not Windows' own, nor a Store app's, whose
/// rules Windows looks after.
fn deletable(program: &str) -> Option<String> {
    let file = system::expand(program);
    let lower = file.to_lowercase();
    let windows = system::expand(r"%SystemRoot%\").to_lowercase();
    let on_a_drive = matches!(lower.as_bytes(), [b'a'..=b'z', b':', b'\\', _, ..]);
    let others = [r"\windowsapps\", r"\wpsystem\"];
    (on_a_drive && !lower.starts_with(&windows) && !others.iter().any(|folder| lower.contains(folder))).then_some(file)
}

/// All rules made on this PC, by their id.
fn rules() -> BTreeMap<String, String> {
    if let Some(rules) = sandbox::pretended(PRETENDED) {
        return serde_json::from_str(&rules).unwrap_or_default();
    }
    let names = system::reg_value_names(Hive::LocalMachine, RULES);
    names.into_iter().filter_map(|id| rule(&id).map(|text| (id, text))).collect()
}

/// The rule of that id, as Windows keeps it, if there is one.
pub fn rule(id: &str) -> Option<String> {
    match sandbox::pretended(PRETENDED) {
        Some(_) => rules().remove(id),
        None => system::reg_string(Hive::LocalMachine, RULES, id),
    }
}

/// The programs that are gone, each with its rules: the id and the text.
fn left_behind(
    rules: BTreeMap<String, String>,
    gone: impl Fn(&str) -> bool,
) -> BTreeMap<String, Vec<(String, String)>> {
    let mut looked: HashMap<String, bool> = HashMap::new();
    let mut programs: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (id, text) in rules {
        let Some(file) = Rule::from_text(&text).and_then(|rule| deletable(&rule.program)) else { continue };
        let key = file.to_lowercase();
        if *looked.entry(key.clone()).or_insert_with(|| gone(&file)) {
            programs.entry(key).or_default().push((id, text));
        }
    }
    programs
}

/// The text as it was meant. Some programs hand Windows their name as UTF-8 where it expects the older Windows-1252,
/// and a dash or an umlaut then turns into two or three odd characters in the rule.
pub fn readable(text: &str) -> String {
    const CODES: [char; 32] = [
        '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}', '\u{2c6}',
        '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}', '\u{8f}', '\u{90}', '\u{2018}', '\u{2019}',
        '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}',
        '\u{153}', '\u{9d}', '\u{17e}', '\u{178}',
    ];
    let byte = |char: char| match char as u32 {
        code @ (0xA0..=0xFF) => Some(code as u8),
        _ => CODES.iter().position(|code| *code == char).map(|at| 0x80 + at as u8),
    };
    let chars: Vec<char> = text.chars().collect();
    let mut result = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        let length = match byte(chars[at]) {
            Some(0xC2..=0xDF) => 2,
            Some(0xE0..=0xEF) => 3,
            Some(0xF0..=0xF4) => 4,
            _ => 1,
        };
        let bytes: Option<Vec<u8>> =
            chars.get(at..at + length).and_then(|part| part.iter().map(|c| byte(*c)).collect());
        match bytes.and_then(|bytes| String::from_utf8(bytes).ok()) {
            Some(meant) => {
                result.push_str(&meant);
                at += length;
            }
            None => {
                result.push(chars[at]);
                at += 1;
            }
        }
    }
    result
}

pub fn items() -> Vec<Item> {
    items_for(&left_behind(rules(), |file| programs::is_gone(Path::new(file))))
}

fn items_for(programs: &BTreeMap<String, Vec<(String, String)>>) -> Vec<Item> {
    let item = |(key, rules): (&String, &Vec<(String, String)>)| {
        let rule = Rule::from_text(&rules.first()?.1)?;
        let count = rules.len();
        Some(Item {
            id: key.clone(),
            name: readable(&rule.name),
            about: format!("Was in {}", deletable(&rule.program)?),
            fact: if count == 1 { "1 rule".to_owned() } else { format!("{count} rules") },
            control: Control::Remove,
            group: Group::Off,
            preview: Preview {
                happens:
                    "Deletes rules that let a program through which isn't there anymore, so nothing stops working."
                        .to_owned(),
                gain: "Another file that turns up in its place isn't let through unasked.".to_owned(),
                cost: "Windows may ask you to allow the program once more if you install it again.".to_owned(),
                back: "Undo under Settings > Changes in this account makes the same rules again.".to_owned(),
                admin: true,
                ..Preview::default()
            },
        })
    };
    let mut items: Vec<Item> = programs.iter().filter_map(item).collect();
    items.sort_by_key(|item| item.name.to_lowercase());
    items
}

/// Removes the rules of the programs, as far as those are still gone. Returns what to say about it.
pub fn run(items: &[Item]) -> Result<String, String> {
    let mut programs = left_behind(rules(), |file| programs::is_gone(Path::new(file)));
    let (mut names, mut steps) = (HashMap::new(), Vec::new());
    for item in items {
        // A program that is back keeps its rules, and isn't named.
        for (id, rule) in programs.remove(&item.id).unwrap_or_default() {
            names.insert(id.clone(), item.name.as_str());
            steps.push(Step::Firewall { id, rule });
        }
    }
    if steps.is_empty() {
        return Ok("Nothing to do: these rules are gone, or their programs are back.".to_owned());
    }
    let (title, _) = removed(&steps, &names);
    changes::journal().apply(steps, |steps| removed(steps, &names))?;
    Ok(format!("{title}."))
}

/// What the list of changes says about these rules being gone, with the programs' names by the rules' ids.
fn removed(steps: &[Step], names: &HashMap<String, &str>) -> (String, String) {
    let mut programs: Vec<&str> = Vec::new();
    for step in steps {
        if let Step::Firewall { id, .. } = step
            && let Some(name) = names.get(id)
            && !programs.contains(name)
        {
            programs.push(name);
        }
    }
    let title = match steps.len() {
        1 => "Removed 1 firewall rule".to_owned(),
        count => format!("Removed {count} firewall rules"),
    };
    (title, format!("Left behind by {}.", crate::apps::and_list(&programs)))
}

/// The program a rule is for, to say what undoing lets through again.
pub fn program(rule: &str) -> Option<String> {
    Some(system::expand(&Rule::from_text(rule)?.program))
}

/// Finds the rules by their id, and removes each that still says the same and whose program is still gone. For each
/// it writes 0 if the rule isn't there anymore, 1 if Windows kept it, or -1, `machine::LEFT_ALONE`.
const REMOVE: &str = r"$k=Get-Item 'HKLM:\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules';$i=@($d|?{$k.GetValue($_.id) -ceq $_.rule -and (Test-Path -LiteralPath $_.file.Substring(0,3)) -and !(Test-Path -LiteralPath $_.file)}|%{$_.id});if($i){Get-NetFirewallRule -PolicyStore PersistentStore|?{$i -ccontains $_.InstanceID}|Remove-NetFirewallRule};foreach($r in $d){W $(if($null -eq $k.GetValue($r.id)){0}elseif($i -ccontains $r.id){1}else{-1})}";
/// Makes a rule from each set of properties. Windows gives it an id of its own.
const RESTORE: &str = r"$p=(New-Object -ComObject HNetCfg.FwPolicy2).Rules;foreach($r in $d){try{$n=New-Object -ComObject HNetCfg.FWRule;foreach($q in $r.PSObject.Properties){$n.($q.Name)=$q.Value};[void]$p.Add($n);W 0}catch{W 1}}";

/// What the script works on: the rules to remove, or with `back` the properties to make them again.
fn data(rules: &[(&str, &str)], back: bool) -> Result<Value, String> {
    // The list of changes is a file any program of this account can write, so what it says is looked at again.
    let known = |(id, text): &(&str, &str)| {
        let rule = Rule::from_text(text)?;
        let file = deletable(&rule.program)?;
        Some(if back { rule.properties() } else { json!({ "id": id, "rule": text, "file": file }) })
    };
    let rules = rules.iter().map(known).collect::<Option<Vec<_>>>();
    rules.map(Value::Array).ok_or_else(|| "The list of changes names a rule this app never removes.".to_owned())
}

/// The rules that aren't there, whatever their id: one made again gets a new one, and undoing twice, as after an
/// error halfway, mustn't make a rule twice.
fn missing<'a>(rules: &[(&'a str, &'a str)], there: &BTreeMap<String, String>) -> Vec<(&'a str, &'a str)> {
    let said = |text: &str| {
        let mut rule = Rule::from_text(text)?;
        rule.program = system::expand(&rule.program).to_lowercase();
        rule.local_ports.sort();
        rule.remote_ports.sort();
        Some(rule)
    };
    let there: Vec<Rule> = there.values().filter_map(|text| said(text)).collect();
    rules.iter().copied().filter(|(_, text)| said(text).is_none_or(|rule| !there.contains(&rule))).collect()
}

/// Removes the rules as administrator, or with `back` makes them again. In a sandbox it only writes that down.
pub fn apply(rules: &[(&str, &str)], back: bool) -> Result<(), String> {
    let missing = if back { missing(rules, &self::rules()) } else { Vec::new() };
    let rules = if back { missing.as_slice() } else { rules };
    if rules.is_empty() {
        return Ok(());
    }
    if services::start_of("mpssvc") == Some(Start::Disabled) {
        return Err("Windows Firewall's service is turned off on this PC, so its rules can't be changed.".to_owned());
    }
    let data = data(rules, back)?;
    if sandbox::on() {
        let mut all = self::rules();
        for (id, text) in rules {
            if back {
                all.insert((*id).to_owned(), (*text).to_owned())
            } else {
                all.remove(*id)
            };
        }
        sandbox::pretend(PRETENDED, &json!(all).to_string());
        return Ok(());
    }
    if cfg!(test) {
        return Err("a test never changes the firewall".to_owned());
    }
    let what = if back { "Making" } else { "Removing" };
    applog::info("firewall", format!("{what} {} rules as administrator", rules.len()));
    let work = if back { RESTORE } else { REMOVE };
    let ran = elevated::run_with("firewall", Duration::from_secs(120), work, &data);
    machine::finished(ran, rules.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: &str = r"v2.33|Action=Allow|Active=TRUE|Dir=In|Protocol=17|Profile=Private|Profile=Public|LPort=27015|LPort2_10=5000-5010|App=C:\Games\Old game\game.exe|Name=Old game|Desc=Old game|Defer=User|";

    fn all(rules: &[(&str, &str)]) -> BTreeMap<String, String> {
        rules.iter().map(|(id, rule)| ((*id).to_owned(), (*rule).to_owned())).collect()
    }

    #[test]
    fn a_rule_is_read_with_all_it_says() {
        let rule = Rule::from_text(GAME).unwrap();
        assert_eq!((rule.protocol, rule.networks, rule.edge, rule.outbound), (Some(17), 6, 3, false));
        assert_eq!(rule.properties()["LocalPorts"], "27015,5000-5010");
        assert_eq!(rule.properties()["Profiles"], 6);
        let names: Vec<_> = rule.properties().as_object().unwrap().keys().cloned().collect();
        let position = |name: &str| names.iter().position(|other| other == name).unwrap();
        assert!(position("Protocol") < position("LocalPorts"), "Windows refuses ports without a protocol");
    }

    #[test]
    fn only_the_programs_whose_rules_went_are_named() {
        let names =
            HashMap::from([("1".to_owned(), "Old game"), ("2".to_owned(), "Old game"), ("3".to_owned(), "Tool")]);
        let step = |id: &str| Step::Firewall { id: id.to_owned(), rule: GAME.to_owned() };
        let says = |ids: &[&str]| removed(&ids.iter().map(|id| step(id)).collect::<Vec<_>>(), &names);
        let said = |title: &str, detail: &str| (title.to_owned(), detail.to_owned());
        assert_eq!(says(&["1", "2", "3"]), said("Removed 3 firewall rules", "Left behind by Old game and Tool."));
        assert_eq!(says(&["2"]), said("Removed 1 firewall rule", "Left behind by Old game."));
    }

    #[test]
    fn only_rules_that_can_be_made_again_are_offered() {
        for (from, to) in [
            ("Action=Allow", "Action=Block"),
            ("Active=TRUE", "Active=FALSE"),
            ("Name=Old game", "Name=@FirewallAPI.dll,-80201"),
            ("Defer=User", "EmbedCtxt=@FirewallAPI.dll,-80200"),
            ("Defer=User", "Svc=upnphost"),
            ("Defer=User", "PFN=S-1-15-2-1"),
            ("Defer=User", "Something=New"),
            ("LPort=27015", "LPort=RPC"),
            ("v2.33|", ""),
        ] {
            assert!(GAME.contains(from));
            assert_eq!(Rule::from_text(&GAME.replace(from, to)), None, "{to}");
        }
    }

    #[test]
    fn programs_of_windows_and_of_the_store_are_left_alone() {
        assert_eq!(deletable(r"C:\Games\game.exe").as_deref(), Some(r"C:\Games\game.exe"));
        assert!(deletable(r"%ProgramFiles%\Maker\app.exe").is_some_and(|file| file.contains(r":\")));
        for program in [
            "System",
            r"%SystemRoot%\System32\svchost.exe",
            r"C:\Program Files\WindowsApps\Maker.App_1.0\app.exe",
            r"C:\Program Files\WpSystem\app.exe",
            r"\\server\share\app.exe",
            r"C:\",
        ] {
            assert_eq!(deletable(program), None, "{program}");
        }
    }

    #[test]
    fn only_a_missing_file_on_a_drive_that_is_there_counts_as_gone() {
        let folder = crate::state::tests::temp_dir("firewall-gone");
        let file = folder.join("app.exe");
        std::fs::write(&file, "").unwrap();
        assert!(!programs::is_gone(&file));
        assert!(programs::is_gone(&folder.join("missing").join("app.exe")));
        let unused = ('D'..='Z').find(|letter| !Path::new(&format!(r"{letter}:\")).exists());
        if let Some(letter) = unused {
            assert!(!programs::is_gone(Path::new(&format!(r"{letter}:\Games\game.exe"))), "the drive may come back");
        }
    }

    #[test]
    fn rules_are_offered_by_program() {
        let other = GAME.replace("Protocol=17", "Protocol=6").replace("Old game\\game", "OLD GAME\\Game");
        let kept = GAME.replace("Old game", "Another game");
        let programs = left_behind(all(&[("a", GAME), ("b", &other), ("c", &kept)]), |file| file.contains("ld"));
        let items = items_for(&programs);
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].name.as_str(), items[0].fact.as_str()), ("Old game", "2 rules"));
        assert!(items[0].recommended() && items[0].preview.admin && !items[0].preview.lasting);
        assert!(items[0].preview.back.contains("in this account"), "the rules are gone for every account");
    }

    #[test]
    fn a_name_written_in_the_wrong_encoding_is_readable() {
        assert_eq!(readable("Remote \u{e2}\u{20ac}\u{201c} help"), "Remote \u{2013} help");
        assert_eq!(readable("M\u{c3}\u{bc}ller \u{2013} M\u{fc}ller"), "M\u{fc}ller \u{2013} M\u{fc}ller");
        for fine in
            ["Old game", "Caf\u{e9}", "\u{c0} la carte \u{2013} 5 \u{20ac}", "\u{e2}\u{20ac}", "\u{65e5}\u{672c}", ""]
        {
            assert_eq!(readable(fine), fine);
        }
    }

    #[test]
    fn a_rule_the_list_of_changes_made_up_is_refused() {
        let made_up = GAME.replace(r"C:\Games\Old game\game.exe", r"%SystemRoot%\System32\cmd.exe");
        assert!(data(&[("a", GAME), ("b", &made_up)], true).is_err());
        assert!(data(&[("a", GAME)], true).is_ok());
    }

    #[test]
    fn a_rule_that_is_back_already_isnt_made_twice() {
        let again = GAME
            .replace(r"C:\Games", r"c:\games")
            .replace("LPort=27015|LPort2_10=5000-5010", "LPort2_10=5000-5010|LPort=27015");
        let other = GAME.replace("Protocol=17", "Protocol=6");
        let there = all(&[("{new id}", &again), ("{windows}", "v2.33|Action=Block|")]);
        assert_eq!(missing(&[("a", GAME), ("b", &other)], &there), [("b", other.as_str())]);
        assert_eq!(missing(&[("a", GAME)], &all(&[])).len(), 1);
    }

    /// Runs the script with real PowerShell, with `swaps` in place of what would change the firewall.
    fn dry_run(work: &str, data: &Value, swaps: &[(&str, &str)], after: &str) -> (Vec<String>, String) {
        let folder = crate::state::tests::temp_dir("firewall-script");
        let message = folder.join("codes.txt");
        let data = elevated::Data::new(&folder, "rules", data.to_string().as_bytes()).unwrap();
        let mut work = work.to_owned();
        for (from, to) in swaps {
            assert!(work.contains(from), "{from}");
            work = work.replace(from, to);
        }
        let output = system::run_hidden(
            &system::powershell(),
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!("{};{after}", elevated::with_data(&work, &data, &message)),
            ],
            Duration::from_secs(60),
        )
        .unwrap();
        let output = [output.stdout, output.stderr].map(|text| String::from_utf8_lossy(&text).into_owned()).concat();
        let codes = std::fs::read_to_string(&message).unwrap_or_default();
        (codes.lines().map(str::to_owned).collect(), output)
    }

    #[test]
    fn the_scripts_fit_on_the_command_line() {
        let folder = Path::new(r"C:\Users\A name of twenty ch\AppData\Local\Temp");
        let path = folder.join("UpdateCheck-firewall-0123456789abcdef.txt");
        let real = elevated::Data::new(&std::env::temp_dir(), "rules", b"[]").unwrap();
        for work in [REMOVE, RESTORE] {
            let script = elevated::with_data(work, &real, &path);
            assert!(!script.contains('"') && script.len() < elevated::LONGEST_SCRIPT, "{}", script.len());
        }
        assert!(REMOVE.contains(RULES), "the script looks where the app does");
    }

    /// Windows' own rule object takes everything a removed rule had. It is never added to the firewall.
    #[test]
    fn windows_takes_the_rule_made_again() {
        let data = data(&[("a", GAME)], true).unwrap();
        let list = "$p=New-Object Collections.ArrayList";
        let swaps = [("$p=(New-Object -ComObject HNetCfg.FwPolicy2).Rules", list)];
        let show = "$n=$p[0];'<'+$n.Name+'|'+$n.ApplicationName+'|'+$n.Protocol+'|'+$n.LocalPorts+'|'+$n.Profiles\
                    +'|'+$n.Direction+'|'+$n.EdgeTraversalOptions+'|'+$n.Enabled+'|'+$n.Action+'>'";
        let (codes, output) = dry_run(RESTORE, &data, &swaps, show);
        assert_eq!(codes, ["0"], "{output}");
        let expected = r"<Old game|C:\Games\Old game\game.exe|17|27015,5000-5010|6|1|3|True|1>";
        assert!(output.contains(expected), "{output}");
    }

    /// With a list of rules of the test's own: one as expected, one changed since, one whose program is back.
    #[test]
    fn only_rules_that_are_still_the_same_are_removed() {
        let key = system::TestKey::new("firewall");
        let folder = crate::state::tests::temp_dir("firewall-back");
        let back = folder.join("game.exe");
        std::fs::write(&back, "").unwrap();
        let here = GAME.replace(r"C:\Games\Old game\game.exe", &back.to_string_lossy());
        let gone = GAME.replace(r"C:\Games\Old game\game.exe", &folder.join("gone.exe").to_string_lossy());
        let ids = [r"TCP Query User{1}C:\gone.exe", "changed", "back"];
        for (id, rule) in ids.iter().zip([&gone, &format!("{gone}Edge=TRUE|"), &here]) {
            system::create_reg_string(Hive::CurrentUser, &key, id, rule).unwrap();
        }
        let data = data(&[(ids[0], &gone), (ids[1], &gone), (ids[2], &here)], false).unwrap();
        let (path, opened) = (format!(r"HKCU:\{}", &*key), format!("$s='{}';$i=@(", &*key));
        let swaps = [
            (r"HKLM:\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules", &*path),
            (
                "Get-NetFirewallRule -PolicyStore PersistentStore",
                "$k.GetValueNames()|%{New-Object PSObject -Property @{InstanceID=$_}}",
            ),
            (
                "Remove-NetFirewallRule",
                "%{[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($s,$true).DeleteValue($_.InstanceID)}",
            ),
            ("$i=@(", &*opened),
        ];
        let (codes, output) = dry_run(REMOVE, &data, &swaps, "");
        let left = system::reg_value_names(Hive::CurrentUser, &key);
        let left_alone = machine::LEFT_ALONE.to_string();
        assert_eq!(codes, ["0", left_alone.as_str(), left_alone.as_str()], "{output}");
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(!left.contains(&ids[0].to_owned()));
    }

    /// Prints what would be offered on this PC. It changes nothing.
    #[test]
    #[ignore = "depends on the PC"]
    fn print_this_pc() {
        let started = std::time::Instant::now();
        let all = rules();
        let count = all.len();
        let known = all.values().filter(|text| Rule::from_text(text).is_some()).count();
        let items = items();
        println!("{count} rules, {known} could be made again, {} programs gone, {:?}", items.len(), started.elapsed());
        items.iter().for_each(|item| println!("{} | {} | {}", item.name, item.about, item.fact));
    }
}
