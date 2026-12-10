use clap::{Parser, Subcommand};
use colored::*;
use memreduct_core::cleaner::{CleanResult, CleanTarget};
use memreduct_core::ipc::{IpcRequest, IpcResponse, resolve_socket_path, send_ipc_request};
use memreduct_core::metrics::{MemoryMetrics, format_bytes};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tokio::time::sleep;

#[derive(Parser, Debug)]
#[command(name = "memreduct")]
#[command(about = "Mem Reduct - Cross-platform System Memory Monitor & Cleaner (Rust)")]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Custom socket path for daemon IPC
    #[arg(long, global = true)]
    socket: Option<PathBuf>,

    /// Override interface language: 'ru' or 'en'
    #[arg(long, global = true)]
    lang: Option<String>,

    /// Output in JSON format
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Show current memory statistics (RAM, Caches, Swap, PSI)
    Status,

    /// Live memory monitor in terminal
    Watch {
        /// Refresh interval in seconds (default: 1.5)
        #[arg(short, long, default_value_t = 1.5)]
        interval: f64,
    },

    /// Clean system memory caches and compact memory
    Clean {
        /// Drop both pagecache and dentries/inodes (default if no target specified)
        #[arg(short = 'c', long)]
        caches: bool,

        /// Drop pagecache only
        #[arg(long)]
        pagecache: bool,

        /// Drop dentries and inodes only
        #[arg(long)]
        dentries: bool,

        /// Compact physical memory (HugePages defragmentation)
        #[arg(short = 'm', long)]
        compact: bool,

        /// Safely flush and reset swap space into RAM
        #[arg(short = 's', long)]
        swap: bool,

        /// Full clean (Linux: all caches and compaction, without resetting swap)
        #[arg(short = 'a', long)]
        all: bool,

        /// Purge Windows standby list
        #[arg(long)]
        standby: bool,

        /// Optimize process working sets (Windows)
        #[arg(short = 'w', long)]
        working_sets: bool,

        /// Flush modified page list (Windows)
        #[arg(long)]
        modified: bool,

        /// Send desktop notification with result
        #[arg(short = 'n', long)]
        notify: bool,
    },

    /// Ping the memreduct-daemon to check status
    Ping,

    /// Manage process exclusion whitelist for memory cleaning
    Whitelist {
        #[command(subcommand)]
        action: Option<WhitelistAction>,
    },

    /// Launch the graphical memory monitor window
    Gui,
}

#[derive(Subcommand, Debug)]
enum WhitelistAction {
    /// List all currently whitelisted processes
    List,
    /// Add a process name to the whitelist (e.g. obs64.exe)
    Add {
        /// Name of the process executable (e.g., obs64.exe, discord.exe)
        process: String,
    },
    /// Remove a process name from the whitelist
    Remove {
        /// Name of the process executable to remove
        process: String,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let socket_path = cli.socket.unwrap_or_else(resolve_socket_path);

    let lang_override = cli.lang.as_deref();

    match cli.command.unwrap_or(Commands::Status) {
        Commands::Status => {
            let metrics = MemoryMetrics::fetch()?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&metrics)?);
            } else {
                print_status(&metrics, lang_override);
            }
        }
        Commands::Watch { interval } => {
            run_watch(interval, lang_override).await?;
        }
        Commands::Ping => match send_ipc_request(&socket_path, &IpcRequest::Ping) {
            Ok(IpcResponse::Pong) => {
                let msg = if is_ru(lang_override) {
                    "Фоновый сервис активен и отвечает (PONG)."
                } else {
                    "Daemon is running and responsive (PONG)."
                };
                println!("{}", msg.green().bold());
            }
            Ok(other) => {
                return Err(format!("Unexpected daemon response: {other:?}").into());
            }
            Err(e) => {
                let msg = if is_ru(lang_override) {
                    "Демон не доступен"
                } else {
                    "Daemon not reachable"
                };
                eprintln!("{}", msg.red().bold());
                return Err(e.into());
            }
        },
        Commands::Clean {
            caches,
            pagecache,
            dentries,
            compact,
            swap,
            all,
            standby,
            working_sets,
            modified,
            notify,
        } => {
            let target = determine_target(
                caches,
                pagecache,
                dentries,
                compact,
                swap,
                all,
                standby,
                working_sets,
                modified,
            );
            execute_clean(target, &socket_path, cli.json, notify, lang_override).await?;
        }
        Commands::Whitelist { action } => {
            handle_whitelist(action.unwrap_or(WhitelistAction::List), lang_override)?;
        }
        Commands::Gui => {
            handle_gui()?;
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn determine_target(
    caches: bool,
    pagecache: bool,
    dentries: bool,
    compact: bool,
    swap: bool,
    all: bool,
    standby: bool,
    working_sets: bool,
    modified: bool,
) -> CleanTarget {
    if all {
        CleanTarget::All
    } else if standby {
        CleanTarget::StandbyList
    } else if working_sets {
        CleanTarget::WorkingSets
    } else if modified {
        CleanTarget::ModifiedPageList
    } else if pagecache {
        CleanTarget::PageCache
    } else if dentries {
        CleanTarget::DentriesInodes
    } else if compact {
        CleanTarget::CompactMemory
    } else if swap {
        CleanTarget::Swap
    } else if caches {
        CleanTarget::AllCaches
    } else {
        // Default action: All Caches
        CleanTarget::AllCaches
    }
}

async fn execute_clean(
    target: CleanTarget,
    socket_path: &Path,
    json_output: bool,
    notify: bool,
    lang_override: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let ru = is_ru(lang_override);

    match memreduct_core::elevate::clean_with_fallback(target, socket_path, true) {
        Ok(res) => {
            if notify {
                send_desktop_notification(&res, ru);
            }
            display_clean_result(&res, json_output, ru)?;
            Ok(())
        }
        Err(err) => {
            let detail = err.to_string();
            if detail.contains("Elevation cancelled") {
                let cancel_msg = if ru {
                    "Повышение прав отменено или завершилось ошибкой."
                } else {
                    "Elevation cancelled or failed."
                };
                eprintln!("{}", cancel_msg.red());
                std::process::exit(1);
            }

            let err_title = if ru {
                "Невозможно очистить память без root-прав"
            } else {
                "Cannot clean memory as non-root user"
            };
            eprintln!("{}: {}", err_title.red().bold(), detail);

            {
                if ru {
                    eprintln!("\nВарианты очистки памяти:");
                    eprintln!(" 1. Запустить memreduct-daemon через systemd:");
                    eprintln!("    {} sudo systemctl start memreduct", "$".cyan());
                    eprintln!(" 2. Или добавить пользователя в группу memreduct:");
                    eprintln!("    {} sudo usermod -aG memreduct $USER", "$".cyan());
                    eprintln!(" 3. Или запустить с sudo:");
                    eprintln!("    {} sudo memreduct clean --all", "$".cyan());
                } else {
                    eprintln!("\nOptions to enable memory cleaning:");
                    eprintln!(" 1. Start memreduct-daemon as systemd service:");
                    eprintln!("    {} sudo systemctl start memreduct", "$".cyan());
                    eprintln!(" 2. Or add your user to the memreduct group:");
                    eprintln!("    {} sudo usermod -aG memreduct $USER", "$".cyan());
                    eprintln!(" 3. Or run CLI with sudo:");
                    eprintln!("    {} sudo memreduct clean --all", "$".cyan());
                }
            }

            std::process::exit(1);
        }
    }
}
fn is_ru(lang_override: Option<&str>) -> bool {
    if let Some(l) = lang_override {
        match l.to_lowercase().as_str() {
            "ru" | "rus" | "russian" => return true,
            "en" | "eng" | "english" => return false,
            _ => {}
        }
    }
    memreduct_core::AppConfig::load().is_russian()
}

fn translate_action(act: &str, ru: bool) -> String {
    if !ru {
        return act.to_string();
    }

    if act.starts_with("Optimized working sets of ") {
        let count = act
            .trim_start_matches("Optimized working sets of ")
            .trim_end_matches(" processes");
        return format!("Оптимизированы рабочие наборы {} процессов", count);
    }
    if act.starts_with("Cleaned working sets of ") {
        return "Оптимизированы рабочие наборы процессов (активное окно и белый список защищены)"
            .into();
    }
    if act.starts_with("Safely preserved active foreground process")
        || act.starts_with("Protected active foreground application")
    {
        return "Активное окно/игра безопасно защищены от сброса памяти".into();
    }
    if act.starts_with("Safely preserved ") && act.ends_with(" whitelisted processes") {
        let count = act
            .trim_start_matches("Safely preserved ")
            .trim_end_matches(" whitelisted processes");
        return format!(
            "Защищено {} процессов из белого списка (OBS, Discord и др.)",
            count
        );
    }
    if act.starts_with("Protected ")
        && act.ends_with(" whitelisted applications (e.g. OBS, Discord)")
    {
        return "Защищены приложения из белого списка (OBS, Discord и др.)".into();
    }

    match act {
        "Flushed dirty pages and dropped Page Cache (1)" => {
            "Сброшены грязные страницы и кэш файлов (1)".into()
        }
        "Flushed dirty pages and dropped Dentries & Inodes (2)" => {
            "Сброшены грязные страницы и кэш метаданных (2)".into()
        }
        "Flushed dirty pages and dropped All Caches (3)" => {
            "Сброшены грязные страницы и все кэши ядра (3)".into()
        }
        "Compacted physical memory (HugePages defragmentation)" | "Compacted physical memory" => {
            "Выполнена дефрагментация физической памяти (HugePages)".into()
        }
        "Flushed Swap into RAM and re-enabled all previously active Swap devices" => {
            "Файл подкачки (Swap) безопасно сброшен в ОЗУ и перезапущен".into()
        }
        "Swap is already empty, skipped swap reset" => "Файл подкачки пуст, сброс пропущен".into(),
        "Purged entire Standby List" | "Purged Standby Cache List" => {
            "Очищен кэш ожидания (Standby List)".into()
        }
        "Purged low-priority Standby List (Priority 0)"
        | "Purged Low Priority (P0) Standby List" => {
            "Очищен низкоприоритетный кэш (Standby Priority 0)".into()
        }
        "Flushed Modified Page List to disk" => {
            "Сброшен список измененных страниц (Modified List) на диск".into()
        }
        "Optimized process working sets (safely protected foreground app)" => {
            "Оптимизированы рабочие наборы процессов (активное приложение защищено)".into()
        }
        "Reset System File Cache working set" => {
            "Сброшен рабочий набор системного файлового кэша".into()
        }
        "Full clean: Working Sets + Standby List + Modified Pages" => {
            "Полная очистка: Рабочие наборы + Список ожидания + Изменённые страницы".into()
        }
        other => other.to_string(),
    }
}

fn send_desktop_notification(res: &CleanResult, ru: bool) {
    let freed = res.freed_bytes;
    let freed_str = if freed >= 0 {
        format_bytes(freed as u64)
    } else {
        format!("-{}", format_bytes((-freed) as u64))
    };
    let title = if ru {
        "Mem Reduct: Память очищена"
    } else {
        "Mem Reduct: Memory Cleaned"
    };
    let body = if ru {
        format!(
            "Освобождено: {}\nЗанято: {:.1}% ({})",
            freed_str,
            res.after.used_percent(),
            format_bytes(res.after.used_bytes)
        )
    } else {
        format!(
            "Freed: {}\nUsed: {:.1}% ({})",
            freed_str,
            res.after.used_percent(),
            format_bytes(res.after.used_bytes)
        )
    };
    let _ = Command::new("notify-send")
        .arg("-a")
        .arg("Mem Reduct")
        .arg(title)
        .arg(body)
        .arg("-i")
        .arg("utilities-system-monitor")
        .spawn();
}

fn display_clean_result(
    res: &CleanResult,
    json: bool,
    ru: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if json {
        println!("{}", serde_json::to_string_pretty(res)?);
        return Ok(());
    }

    let header = if ru {
        "=== Очистка памяти завершена ==="
    } else {
        "=== Memory Clean Completed ==="
    };
    println!("\n{}", header.green().bold());
    for action in &res.actions_performed {
        println!(" {} {}", "✔".green(), translate_action(action, ru));
    }
    for warning in &res.warnings {
        println!(" {} {}", "⚠".yellow(), warning);
    }

    let stats_title = if ru {
        "Статистика:"
    } else {
        "Statistics:"
    };
    println!("\n{}", stats_title.bold());

    let before_label = if ru {
        "Занято RAM до:   "
    } else {
        "Used RAM before: "
    };
    let after_label = if ru {
        "Занято RAM после:"
    } else {
        "Used RAM after:  "
    };
    println!(
        " {}{} ({:.1}%)",
        before_label,
        format_bytes(res.before.used_bytes),
        res.before.used_percent()
    );
    println!(
        " {}{} ({:.1}%)",
        after_label,
        format_bytes(res.after.used_bytes),
        res.after.used_percent()
    );

    let diff = res.freed_bytes;
    if diff >= 0 {
        let freed_label = if ru {
            "Всего освобождено памяти:"
        } else {
            "Total memory freed:"
        };
        println!(
            " {} {}",
            freed_label,
            format_bytes(diff as u64).green().bold()
        );
    } else {
        let change_label = if ru {
            "Изменение памяти:"
        } else {
            "Memory change:"
        };
        println!(
            " {} -{}",
            change_label,
            format_bytes((-diff) as u64).yellow()
        );
    }
    println!();

    Ok(())
}

fn print_status(m: &MemoryMetrics, lang_override: Option<&str>) {
    let ru = is_ru(lang_override);
    let os_name = "Linux";
    let title = if ru {
        format!("Mem Reduct ({} Версия)", os_name)
    } else {
        format!("Mem Reduct ({} Edition)", os_name)
    };
    println!("\n{}", title.bold().cyan());
    println!("{}", "=========================================".cyan());

    // RAM Bar
    let used_pct = m.used_percent();
    let bar = render_bar(used_pct);
    let pct_colored = if used_pct < 60.0 {
        format!("{:.1}%", used_pct).green().bold()
    } else if used_pct < 85.0 {
        format!("{:.1}%", used_pct).yellow().bold()
    } else {
        format!("{:.1}%", used_pct).red().bold()
    };

    let ram_title = if ru {
        "Физическая память (ОЗУ):"
    } else {
        "Physical Memory (RAM):"
    };
    println!("\n{}", ram_title.bold());
    println!(" {} {}", bar, pct_colored);

    let (l_used, l_avail, l_free, l_total) = if ru {
        ("Занято:     ", "Доступно:  ", "Свободно:   ", "Всего:     ")
    } else {
        ("Used:       ", "Available: ", "Free:       ", "Total:     ")
    };

    println!(
        " {} {:>10}  |  {} {:>10}",
        l_used,
        format_bytes(m.used_bytes).yellow(),
        l_avail,
        format_bytes(m.available_bytes).green()
    );
    println!(
        " {} {:>10}  |  {} {:>10}",
        l_free,
        format_bytes(m.free_bytes),
        l_total,
        format_bytes(m.total_bytes).bold()
    );

    // Caches & Buffers
    let cache_title = if ru {
        "Кэши и буферы:"
    } else {
        "Caches & Buffers:"
    };
    println!("\n{}", cache_title.bold());

    let (l_page, l_buf, l_rec, l_dirty, l_slab, l_srec) = if ru {
        (
            "Кэш файлов: ",
            "Буферы:    ",
            "Очищаемый:  ",
            "Грязные:   ",
            "Кэш ядра:   ",
            "Очищ. Slab:",
        )
    } else {
        (
            "Page Cache: ",
            "Buffers:   ",
            "Reclaimable:",
            "Dirty:     ",
            "Slab Total: ",
            "SReclaim:  ",
        )
    };

    println!(
        " {} {:>10}  |  {} {:>10}",
        l_page,
        format_bytes(m.cached_bytes),
        l_buf,
        format_bytes(m.buffers_bytes)
    );
    println!(
        " {} {:>10}  |  {} {:>10}",
        l_rec,
        format_bytes(m.reclaimable_cache_bytes).cyan(),
        l_dirty,
        format_bytes(m.dirty_bytes)
    );
    println!(
        " {} {:>10}  |  {} {:>10}",
        l_slab,
        format_bytes(m.slab_bytes),
        l_srec,
        format_bytes(m.sreclaimable_bytes)
    );

    // Swap / Zram
    let swap_title = if ru {
        "Раздел подкачки (Swap):"
    } else {
        "Swap Space:"
    };
    println!("\n{}", swap_title.bold());
    if !m.swap_metrics_available {
        println!(
            "{}",
            if ru {
                " Данные о подкачке недоступны."
            } else {
                " Swap metrics unavailable."
            }
        );
    } else if m.swap_total_bytes > 0 {
        let swap_pct = m.swap_used_percent();
        let (l_su, l_st) = if ru {
            ("Swap занято: ", "Swap всего: ")
        } else {
            ("Swap Used:  ", "Swap Total: ")
        };
        println!(
            " {} {:>10} ({:.1}%) | {} {:>10}",
            l_su,
            format_bytes(m.swap_used_bytes).yellow(),
            swap_pct,
            l_st,
            format_bytes(m.swap_total_bytes)
        );
    } else {
        let no_swap = if ru {
            " Swap не настроен или отключен."
        } else {
            " Swap is not configured or disabled."
        };
        println!("{}", no_swap);
    }

    for z in &m.zram {
        let (l_raw, l_compr, l_saved) = if ru {
            ("Исходный", "Сжатый", "Сэкономлено")
        } else {
            ("Raw", "Compr", "Saved")
        };
        println!(
            " ZRAM ({}):  {} {} -> {} {} (Ratio: {:.2}x, {}: {})",
            z.device,
            l_raw,
            format_bytes(z.orig_data_bytes),
            l_compr,
            format_bytes(z.compr_data_bytes),
            z.compression_ratio(),
            l_saved,
            format_bytes(z.space_saved_bytes()).green()
        );
    }

    // Pressure Stall Information (PSI)
    if let Some(psi) = &m.psi {
        let psi_title = if ru {
            "Давление на память ядра (PSI):"
        } else {
            "Memory Pressure (PSI):"
        };
        println!("\n{}", psi_title.bold());
        let (l_some, l_full) = if ru {
            ("Задержка (Some):", "Простой (Full): ")
        } else {
            ("Some:           ", "Full:           ")
        };
        println!(
            " {} 10s={:.2}%, 60s={:.2}%, 300s={:.2}%",
            l_some, psi.some.avg10, psi.some.avg60, psi.some.avg300
        );
        println!(
            " {} 10s={:.2}%, 60s={:.2}%, 300s={:.2}%",
            l_full, psi.full.avg10, psi.full.avg60, psi.full.avg300
        );
    }
    println!();
}

fn render_bar(percentage: f64) -> String {
    let width = 30;
    let filled = ((percentage / 100.0) * width as f64).round() as usize;
    let filled = filled.min(width);
    let empty = width.saturating_sub(filled);

    let fill_str = "=".repeat(filled);
    let empty_str = " ".repeat(empty);

    let colored_fill = if percentage < 60.0 {
        fill_str.green()
    } else if percentage < 85.0 {
        fill_str.yellow()
    } else {
        fill_str.red()
    };

    format!("[{}{}]", colored_fill, empty_str)
}

async fn run_watch(
    interval_secs: f64,
    lang_override: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let dur = Duration::from_secs_f64(interval_secs.max(0.2));
    let ru = is_ru(lang_override);

    loop {
        // Clear terminal screen
        print!("\x1B[2J\x1B[1;1H");
        let metrics = MemoryMetrics::fetch()?;
        print_status(&metrics, lang_override);
        let note = if ru {
            format!(
                "(Обновление каждые {:.1}с. Нажмите Ctrl+C для выхода)",
                interval_secs
            )
        } else {
            format!(
                "(Refreshing every {:.1}s. Press Ctrl+C to exit)",
                interval_secs
            )
        };
        println!("{}", note.dimmed());

        tokio::select! {
            _ = sleep(dur) => {},
            _ = tokio::signal::ctrl_c() => {
                let exit_msg = if ru { "Выход из мониторинга." } else { "Exiting monitor." };
                println!("\n{}", exit_msg);
                break;
            }
        }
    }

    Ok(())
}

fn handle_whitelist(
    action: WhitelistAction,
    lang_override: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let ru = is_ru(lang_override);
    let mut config = memreduct_core::AppConfig::load();

    match action {
        WhitelistAction::List => {
            let header = if ru {
                "=== Белый список защищённых процессов ==="
            } else {
                "=== Whitelisted Process Exclusions ==="
            };
            println!("\n{}", header.cyan().bold());
            for item in &config.whitelist {
                println!(" {} {}", "✔".green(), item);
            }
            println!();
        }
        WhitelistAction::Add { process } => {
            let proc_lower = process.trim().to_lowercase();
            if proc_lower.is_empty() {
                return Ok(());
            }
            if proc_lower.chars().any(char::is_control) {
                return Err("Process name must not contain control characters".into());
            }
            let before = config.clone();
            if !config
                .whitelist
                .iter()
                .any(|name| name.to_lowercase() == proc_lower)
            {
                config.whitelist.push(proc_lower.clone());
            }
            config.save_changes(&before)?;
            let msg = if ru {
                format!("Процесс '{}' успешно добавлен в белый список.", proc_lower)
            } else {
                format!("Process '{}' successfully added to whitelist.", proc_lower)
            };
            println!("{} {}", "✔".green(), msg);
        }
        WhitelistAction::Remove { process } => {
            let proc_lower = process.trim().to_lowercase();
            if proc_lower.is_empty() {
                return Ok(());
            }
            let before = config.clone();
            config
                .whitelist
                .retain(|name| name.to_lowercase() != proc_lower);
            config.save_changes(&before)?;
            let msg = if ru {
                format!("Процесс '{}' удален из белого списка.", proc_lower)
            } else {
                format!("Process '{}' removed from whitelist.", proc_lower)
            };
            println!("{} {}", "✔".green(), msg);
        }
    }
    Ok(())
}

fn handle_gui() -> Result<(), Box<dyn std::error::Error>> {
    let bin_name = "memreduct-gui";

    if let Some(gui_path) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join(bin_name)))
        .filter(|p| p.exists())
    {
        std::process::Command::new(gui_path).spawn()?;
        return Ok(());
    }
    std::process::Command::new("memreduct-gui").spawn()?;
    Ok(())
}
