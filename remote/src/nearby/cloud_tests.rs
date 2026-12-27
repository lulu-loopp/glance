//! Files kept in the cloud alone, sent: a folder of the test's own is one whose files Windows has brought by what keeps them
//! (its Cloud Files, as OneDrive's are), here by the test, as slowly as it says.

use std::ffi::c_void;

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::STATUS_SUCCESS;
use windows::Win32::Storage::CloudFilters::*;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO};

use super::link::Outgoing;
use super::send::State;
use super::*;

/// What is brought at once.
const BROUGHT: usize = 4096;

struct Cloud {
    folder: PathBuf,
    connected: CF_CONNECTION_KEY,
    /// How long each part takes, as the callback has it.
    every: *mut Duration,
}

impl Cloud {
    /// `files` in `folder`, each `parts` parts long, a part brought `every` so long.
    fn of(folder: PathBuf, files: &[&str], parts: usize, every: Duration) -> Cloud {
        std::fs::create_dir_all(&folder).unwrap();
        let root = HSTRING::from(folder.as_path());
        let named = |name: &str| HSTRING::from(name);
        let (provider, version) = (named("Glance's tests"), named("1"));
        let registration = CF_SYNC_REGISTRATION { StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32, ProviderName: PCWSTR(provider.as_ptr()), ProviderVersion: PCWSTR(version.as_ptr()), ..Default::default() };
        let policies = CF_SYNC_POLICIES {
            StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
            Hydration: CF_HYDRATION_POLICY { Primary: CF_HYDRATION_POLICY_FULL, ..Default::default() },
            Population: CF_POPULATION_POLICY { Primary: CF_POPULATION_POLICY_ALWAYS_FULL, ..Default::default() },
            ..Default::default()
        };
        let every = Box::into_raw(Box::new(every));
        let calls = [CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_FETCH_DATA, Callback: Some(brings) }, CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_NONE, Callback: None }];
        let connected = unsafe {
            CfRegisterSyncRoot(&root, &registration, &policies, CF_REGISTER_FLAG_NONE).unwrap();
            CfConnectSyncRoot(&root, calls.as_ptr(), Some(every as *const c_void), CF_CONNECT_FLAG_NONE).unwrap()
        };
        for file in files {
            let name = named(file);
            let mut placed = [CF_PLACEHOLDER_CREATE_INFO {
                RelativeFileName: PCWSTR(name.as_ptr()),
                FsMetadata: CF_FS_METADATA { BasicInfo: FILE_BASIC_INFO { FileAttributes: FILE_ATTRIBUTE_NORMAL.0, ..Default::default() }, FileSize: (parts * BROUGHT) as i64 },
                FileIdentity: b"it" as *const _ as *const c_void,
                FileIdentityLength: 2,
                Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
                ..Default::default()
            }];
            unsafe { CfCreatePlaceholders(&root, &mut placed, CF_CREATE_FLAG_NONE, None) }.unwrap();
        }
        Cloud { folder, connected, every }
    }

    fn file(&self, name: &str) -> Outgoing {
        Outgoing::File { path: self.folder.join(name), name: name.into() }
    }
}

impl Drop for Cloud {
    fn drop(&mut self) {
        unsafe {
            let _ = CfDisconnectSyncRoot(self.connected);
            let _ = CfUnregisterSyncRoot(&HSTRING::from(self.folder.as_path()));
            drop(Box::from_raw(self.every));
        }
    }
}

/// What a file is asked for is brought, a part after the other.
unsafe extern "system" fn brings(of: *const CF_CALLBACK_INFO, asked: *const CF_CALLBACK_PARAMETERS) {
    let (of, asked) = unsafe { (&*of, (*asked).Anonymous.FetchData) };
    let every = unsafe { *(of.CallbackContext as *const Duration) };
    let info = CF_OPERATION_INFO { StructSize: size_of::<CF_OPERATION_INFO>() as u32, Type: CF_OPERATION_TYPE_TRANSFER_DATA, ConnectionKey: of.ConnectionKey, TransferKey: of.TransferKey, RequestKey: of.RequestKey, ..Default::default() };
    let part = [b'c'; BROUGHT];
    for at in (asked.RequiredFileOffset..asked.RequiredFileOffset + asked.RequiredLength).step_by(BROUGHT) {
        std::thread::sleep(every);
        let data = CF_OPERATION_PARAMETERS_0_0 { CompletionStatus: STATUS_SUCCESS, Buffer: part.as_ptr() as *const c_void, Offset: at, Length: BROUGHT as i64, ..Default::default() };
        let mut brought = CF_OPERATION_PARAMETERS { ParamSize: size_of::<CF_OPERATION_PARAMETERS>() as u32, Anonymous: CF_OPERATION_PARAMETERS_0 { TransferData: data } };
        // (Nobody wants it any longer: the sending was cancelled.)
        if unsafe { CfExecute(&info, &mut brought) }.is_err() {
            return;
        }
    }
}

fn elsewhere(path: &Path) -> bool {
    fetch::in_the_cloud(&std::fs::metadata(path).unwrap())
}

fn states(heard: &Heard) -> Vec<State> {
    heard.events.lock().unwrap().iter().filter_map(|event| if let Event::Sending { state, .. } = event { Some(state.clone()) } else { None }).collect()
}

/// Every file kept in the cloud alone is here before the device is asked, told meanwhile as being got ready.
#[test]
fn files_in_the_cloud_are_here_before_the_device_is_asked() {
    let both = both("cloud", None, Kept::default());
    let cloud = Cloud::of(folder("cloud-files"), &["a.bin", "b.bin"], 2, Duration::from_millis(200));
    let files = [cloud.file("a.bin"), cloud.file("b.bin")];
    let paths = ["a.bin", "b.bin"].map(|name| cloud.folder.join(name));
    assert!(paths.iter().all(|path| elsewhere(path)));
    let (asked, seen) = std::sync::mpsc::channel();
    let device = answering_with(&both.sender, move |head| {
        let offered = head.path.ends_with("/prepare-upload");
        if offered {
            asked.send(paths.iter().any(|path| elsewhere(path))).unwrap();
        }
        (200, offered.then(|| json!({ "sessionId": "s", "files": { "f0": "t", "f1": "t" } }).to_string()))
    });
    let heard = Arc::new(Heard::default());
    let told: Arc<dyn Told> = heard.clone();
    assert!(send::send(&both.sender, &both.me, &device, &files, 7, &told, &send::Job::default()));
    let states = states(&heard);
    assert_eq!((seen.try_iter().collect::<Vec<_>>(), states.last()), (vec![false], Some(&State::Sent)), "{states:?}");
    let ready = states.iter().take_while(|state| **state == State::Sending { done: 0, of: 0 }).count();
    assert!(ready >= 3 && states[ready] == State::Waiting, "{states:?}");
}

/// Cancelled while a file is brought, the sending ends at once, nobody asked.
#[test]
fn a_sending_is_cancelled_while_a_file_is_brought() {
    let both = both("cloud-cancelled", None, Kept::default());
    let cloud = Cloud::of(folder("cloud-cancelled-files"), &["a.bin"], 2, Duration::from_millis(1500));
    let (job, heard) = (Arc::new(send::Job::default()), Arc::new(Heard::default()));
    let asked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = asked.clone();
    let device = answering_with(&both.sender, move |_| {
        seen.store(true, std::sync::atomic::Ordering::SeqCst);
        (500, None)
    });
    let (own, me, file, going, told) = (tls::Own::in_folder(&both.sender_folder).unwrap(), both.me.clone(), cloud.file("a.bin"), job.clone(), heard.clone() as Arc<dyn Told>);
    let sends = std::thread::spawn(move || send::send(&own, &me, &device, &[file], 7, &told, &going));
    till(|| !states(&heard).is_empty());
    let began = std::time::Instant::now();
    job.cancel();
    assert!(sends.join().unwrap());
    assert!(began.elapsed() < Duration::from_secs(1));
    assert_eq!((states(&heard).last(), asked.load(std::sync::atomic::Ordering::SeqCst)), (Some(&State::Cancelled), false));
}

/// A page's phone is offered a file once it is here.
#[test]
fn a_page_is_offered_a_file_in_the_cloud_once_it_is_here() {
    let cloud = Cloud::of(folder("cloud-page-files"), &["a.bin"], 2, Duration::from_millis(200));
    let (pages, heard) = (page::Pages::default(), Arc::new(Heard::default()));
    pages.hold("a1", 1, &[cloud.file("a.bin")], Arc::new(send::Job::default()), heard.clone());
    assert!(!elsewhere(&cloud.folder.join("a.bin")));
    let states = states(&heard);
    assert!(states.len() > 1 && states[0] == State::Sending { done: 0, of: 0 } && states.last() == Some(&State::Held), "{states:?}");
}
