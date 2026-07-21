
use sysinfo::Uid;
use sysinfo::{System, get_current_pid};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, GetPriorityClass, HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, SetPriorityClass,
};

const FLAGS: &[&str] = &["discord", "chrome", "spotify", "steam"];

fn main() {
    let mut sys = System::new_all();
    sys.refresh_all();

    let current_pid = get_current_pid().ok().expect("Can't get current PID");
    let current_user = sys
        .process(current_pid)
        .and_then(|p| p.user_id())
        .expect("Can't determine current user");

    let processes = get_high_priority_processes(&sys, current_user);
    let mut high_priority_processes = Vec::new();
    for process in processes {
        let process_name = process.1.to_lowercase();
        if FLAGS.iter().any(|flag| process_name.contains(flag)) {
            high_priority_processes.push(process);
        }
    }
    for process in high_priority_processes {
        println!("Setting priority for process: {}", process.1);
        set_process_priority(process.0);
    }
    println!("Done, press Enter to leave...");
    std::io::stdin().read_line(&mut String::new()).ok();
}

fn get_high_priority_processes(sys: &System, current_user: &Uid) -> Vec<(u32, String)> {
    let mut processes = Vec::new();
    for (pid, process) in sys.processes() {
        if process.user_id() == Some(current_user) {
            let pid_u32 = pid.as_u32();
            if get_process_priority(pid_u32) == Some(ABOVE_NORMAL_PRIORITY_CLASS.0)
                || get_process_priority(pid_u32) == Some(HIGH_PRIORITY_CLASS.0)
            {
                processes.push((pid_u32, process.name().to_owned()));
            }
        }
    }
    processes
}

fn get_process_priority(pid: u32) -> Option<u32> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let priority = GetPriorityClass(handle);
        let _ = CloseHandle(handle);

        if priority == 0 { None } else { Some(priority) }
    }
}

fn set_process_priority(pid: u32) -> Option<()> {
    unsafe {
        let handle = OpenProcess(PROCESS_SET_INFORMATION, false, pid).ok()?;
        SetPriorityClass(handle, NORMAL_PRIORITY_CLASS).ok()?;
        let _ = CloseHandle(handle);
        Some(())
    }
}
