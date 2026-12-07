//! 詳細資料: every process on the machine, one a row, whoever it belongs to.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gtk::{glib, prelude::*};

use super::{
    footer,
    proc::{self, Proc},
    rates,
    table::{Column, Table},
};

#[derive(Clone, Debug)]
pub struct Detail {
    pub pid: i32,
    pub name: String,
    state: char,
    user: String,
    /// Share of the whole machine's CPU, in percent.
    pub cpu: f64,
    /// None for a kernel thread, which has none of its own.
    pub memory: Option<u64>,
    /// Bytes a second.
    pub disk: f64,
    pub threads: u32,
    command: String,
}

/// The kernel's letter for what a process is doing, in words.
fn state_text(state: char) -> &'static str {
    match state {
        'R' => "執行中",
        'S' => "睡眠中",
        'I' => "閒置",
        // Not to be woken until what it waits for, mostly a disk, is done.
        'D' => "等待中",
        'T' | 't' => "已暫停",
        'Z' => "已結束",
        _ => "",
    }
}

pub struct Details {
    pub root: gtk::Box,
    pub table: Rc<Table<Detail, i32>>,
    count: gtk::Label,
    /// Each process's command line, with when it started and its name: one that becomes
    /// another program keeps its number, and is read again.
    commands: RefCell<HashMap<i32, (u64, String, String)>>,
    users: RefCell<HashMap<u32, String>>,
}

impl Details {
    /// `query` is what is searched for, in lower case.
    pub fn new(query: impl Fn() -> String + 'static) -> Self {
        let columns = [
            Column {
                title: "名稱",
                width: Some(200),
                number: false,
                text: |detail: &Detail| detail.name.clone(),
                order: |a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            },
            Column {
                title: "PID",
                width: Some(80),
                number: true,
                text: |detail: &Detail| detail.pid.to_string(),
                order: |a, b| a.pid.cmp(&b.pid),
            },
            Column {
                title: "狀態",
                width: Some(80),
                number: false,
                text: |detail: &Detail| state_text(detail.state).to_string(),
                order: |a, b| state_text(a.state).cmp(state_text(b.state)),
            },
            Column {
                title: "使用者",
                width: Some(100),
                number: false,
                text: |detail: &Detail| detail.user.clone(),
                order: |a, b| a.user.cmp(&b.user),
            },
            Column {
                title: "CPU",
                width: Some(80),
                number: true,
                text: |detail: &Detail| format!("{:.1}%", detail.cpu),
                order: |a, b| a.cpu.total_cmp(&b.cpu),
            },
            Column {
                title: "記憶體",
                width: Some(100),
                number: true,
                text: |detail: &Detail| detail.memory.map(|memory| glib::format_size(memory).to_string()).unwrap_or_default(),
                order: |a, b| a.memory.cmp(&b.memory),
            },
            Column {
                title: "執行緒",
                width: Some(80),
                number: true,
                text: |detail: &Detail| detail.threads.to_string(),
                order: |a, b| a.threads.cmp(&b.threads),
            },
            Column {
                title: "命令列",
                width: None,
                number: false,
                text: |detail: &Detail| detail.command.clone(),
                order: |a, b| a.command.cmp(&b.command),
            },
        ];
        let table = Table::new(
            &columns,
            |detail| detail.pid,
            move |detail| {
                let query = query();
                detail.name.to_lowercase().contains(&query)
                    || detail.command.to_lowercase().contains(&query)
                    || detail.pid.to_string() == query
            },
        );
        // What uses the most first, as the page is opened to find it.
        table.sort_by(4, true);
        let count = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&table.root);
        root.append(&footer(&[&count]));
        Self {
            root,
            table,
            count,
            commands: RefCell::default(),
            users: RefCell::default(),
        }
    }

    /// Shows the processes, with what each used since the reading in `before`, `seconds`
    /// and `elapsed` clock ticks of every core ago.
    pub fn show(&self, procs: &[Proc], before: &HashMap<i32, Proc>, elapsed: f64, seconds: f64) {
        let mut known = self.commands.take();
        let mut commands = HashMap::with_capacity(procs.len());
        let mut users = self.users.borrow_mut();
        let rows: Vec<Detail> = procs
            .iter()
            .map(|proc| {
                let command = match known.remove(&proc.pid) {
                    Some((started, name, command)) if started == proc.started && name == proc.name => command,
                    _ => proc::command_line(proc.pid).unwrap_or_default(),
                };
                commands.insert(proc.pid, (proc.started, proc.name.clone(), command.clone()));
                let (cpu, disk) = rates(proc, before, elapsed, seconds);
                Detail {
                    pid: proc.pid,
                    name: proc.name.clone(),
                    state: proc.state,
                    user: users
                        .entry(proc.uid)
                        .or_insert_with(|| proc::user_name(proc.uid).unwrap_or_else(|| proc.uid.to_string()))
                        .clone(),
                    cpu,
                    memory: proc.memory,
                    disk,
                    threads: proc.threads,
                    command,
                }
            })
            .collect();
        drop(users);
        self.commands.replace(commands);
        let threads: u32 = rows.iter().map(|detail| detail.threads).sum();
        self.count
            .set_label(&format!("{} 個程序 · {threads} 個執行緒", rows.len()));
        self.table.update(rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_is_told_in_words() {
        assert_eq!((state_text('R'), state_text('S'), state_text('I')), ("執行中", "睡眠中", "閒置"));
        assert_eq!(state_text('?'), "");
    }
}
