//! The files Windows Search says hold the words, where it keeps what files hold (its service running): only to have
//! them read first, never as what is found. It keeps only the folders it is set to (the user's own, as it is set up),
//! may be behind what was written since, and meets words as its word breaker cuts the text (a word within another, or
//! Chinese cut otherwise, it does not meet): what a file holds is what Glance reads of it.

use std::collections::HashSet;

/// How many files it is asked for at most.
const MOST: usize = 5000;

/// The paths (folded) of the files Windows Search says hold every one of `words` (as words, or the starts of words),
/// as many as `MOST` (see `asked`). None where it cannot be asked.
pub(super) fn holding(words: &[String]) -> Option<HashSet<String>> {
    use windows::core::{Interface, HSTRING, IUnknown, GUID};
    use windows::Win32::System::Com::{CLSIDFromProgID, CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::System::Search::*;
    // (DBGUID_DEFAULT: the command's dialect, the provider's own.)
    const DIALECT: GUID = GUID::from_u128(0xC8B521FB_5CF3_11CE_ADE5_00AA0044773D);
    let sql = asked(words)?;
    // (Made before what is made of COM, so left after all of it is let go, early returns too.)
    let _com = Com::ready();
    unsafe {
        let source: IDBInitialize = CoCreateInstance(&CLSIDFromProgID(windows::core::w!("Search.CollatorDSO")).ok()?, None, CLSCTX_INPROC_SERVER).ok()?;
        source.Initialize().ok()?;
        let session = source.cast::<IDBCreateSession>().ok()?.CreateSession(None, &IDBCreateCommand::IID).ok()?;
        let command: ICommandText = session.cast::<IDBCreateCommand>().ok()?.CreateCommand(None, &ICommandText::IID).ok()?.cast().ok()?;
        command.SetCommandText(&DIALECT, &HSTRING::from(sql)).ok()?;
        let mut rows: Option<IUnknown> = None;
        command.Execute(None, &IRowset::IID, None, None, Some(&mut rows)).ok()?;
        let rows: IRowset = rows?.cast().ok()?;
        // Each row's path, bound as text held in the row read.
        #[repr(C)]
        struct Row {
            path: [u16; 1024],
            length: usize,
            status: u32,
        }
        let binding = DBBINDING {
            iOrdinal: 1,
            obValue: std::mem::offset_of!(Row, path),
            obLength: std::mem::offset_of!(Row, length),
            obStatus: std::mem::offset_of!(Row, status),
            pTypeInfo: std::mem::ManuallyDrop::new(None),
            pObject: std::ptr::null_mut(),
            pBindExt: std::ptr::null_mut(),
            dwPart: (DBPART_VALUE.0 | DBPART_LENGTH.0 | DBPART_STATUS.0) as u32,
            dwMemOwner: DBMEMOWNER_CLIENTOWNED.0 as u32,
            eParamIO: DBPARAMIO_NOTPARAM.0 as u32,
            cbMaxLen: std::mem::size_of::<[u16; 1024]>(),
            dwFlags: 0,
            wType: DBTYPE_WSTR.0 as u16,
            bPrecision: 0,
            bScale: 0,
        };
        let accessors: IAccessor = rows.cast().ok()?;
        let mut accessor = HACCESSOR::default();
        accessors.CreateAccessor(DBACCESSOR_ROWDATA.0 as u32, 1, &binding, std::mem::size_of::<Row>(), &mut accessor, None).ok()?;
        let mut found = HashSet::new();
        let mut handles = [0usize; 256];
        loop {
            let mut got = 0usize;
            let mut into = handles.as_mut_ptr();
            let fetched = (Interface::vtable(&rows).GetNextRows)(Interface::as_raw(&rows), 0, 0, handles.len() as isize, &mut got, &mut into);
            if fetched.is_err() {
                break;
            }
            for &handle in &handles[..got.min(handles.len())] {
                let mut row = Row { path: [0; 1024], length: 0, status: 0 };
                // (DBSTATUS_S_OK, and the whole of it held: no longer path cut short.)
                if rows.GetData(handle, accessor, (&mut row as *mut Row).cast()).is_ok() && row.status == 0 {
                    let units = (row.length / 2).min(row.path.len());
                    found.insert(String::from_utf16_lossy(&row.path[..units]).to_lowercase());
                }
            }
            let _ = rows.ReleaseRows(got, handles.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut());
            if fetched == DB_S_ENDOFROWSET || got < handles.len() {
                break;
            }
        }
        let _ = accessors.ReleaseAccessor(accessor, None);
        Some(found)
    }
}

/// COM made ready on this thread (its threads shared), left again as this is dropped where it was made ready here:
/// not where the thread had it ready otherwise (as one of a single thread), which is not this one's to leave.
struct Com(bool);

impl Com {
    fn ready() -> Com {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        // (S_OK, or S_FALSE where it was made ready so already: each to be left once.)
        Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

/// What Windows Search is asked for `words`: the files holding each that has a letter or a digit (one of punctuation
/// alone it keeps no word for, so asked for it, it meets nothing, though Glance's own reading meets it). None where
/// no word has one.
fn asked(words: &[String]) -> Option<String> {
    let met: Vec<String> = words
        .iter()
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .map(|word| format!("CONTAINS(System.Search.Contents, '\"{}*\"')", word.replace(['"', '*'], " ").replace('\'', "''").trim()))
        .collect();
    if met.is_empty() {
        return None;
    }
    Some(format!("SELECT TOP {MOST} System.ItemPathDisplay FROM SystemIndex WHERE SCOPE='file:' AND {}", met.join(" AND ")))
}

#[cfg(test)]
mod tests {
    fn asked(words: &[&str]) -> Option<String> {
        super::asked(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    }

    /// Windows Search is asked for the words with a letter or a digit, punctuation alone left to Glance's reading, and
    /// not asked where no word has one.
    #[test]
    fn words_of_punctuation_alone_are_not_asked_for() {
        let glance = "SELECT TOP 5000 System.ItemPathDisplay FROM SystemIndex WHERE SCOPE='file:' AND CONTAINS(System.Search.Contents, '\"glance*\"')";
        assert_eq!(asked(&["glance"]).as_deref(), Some(glance));
        assert_eq!(asked(&["glance", "\""]).as_deref(), Some(glance));
        assert_eq!(asked(&["-", "glance", "——"]).as_deref(), Some(glance));
        assert_eq!(asked(&["o'brien", "2027"]).as_deref(), Some("SELECT TOP 5000 System.ItemPathDisplay FROM SystemIndex WHERE SCOPE='file:' AND CONTAINS(System.Search.Contents, '\"o''brien*\"') AND CONTAINS(System.Search.Contents, '\"2027*\"')"));
        assert_eq!(asked(&["预算"]).as_deref(), Some("SELECT TOP 5000 System.ItemPathDisplay FROM SystemIndex WHERE SCOPE='file:' AND CONTAINS(System.Search.Contents, '\"预算*\"')"));
        assert_eq!(asked(&["\"", "*", "-"]), None);
        assert_eq!(asked(&[]), None);
    }

    /// COM made ready for the index is left as it is let go, so the thread can have it otherwise after: where the
    /// thread had it ready otherwise, it is not left.
    #[test]
    fn com_is_left_as_it_was_found() {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
        std::thread::spawn(|| {
            let com = super::Com::ready();
            assert!(com.0);
            assert_eq!(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }, RPC_E_CHANGED_MODE);
            drop(com);
            assert_eq!(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }, S_OK);
            let com = super::Com::ready();
            assert!(!com.0);
            drop(com);
            assert_eq!(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }, S_FALSE);
            unsafe {
                CoUninitialize();
                CoUninitialize();
            }
        })
        .join()
        .unwrap();
    }

    /// What Windows Search on this PC says holds the words in `GLANCE_TEST_WORDS` (by hand: the PC's own index).
    #[test]
    #[ignore = "asks this PC's Windows Search"]
    fn windows_search_is_asked() {
        let words: Vec<String> = std::env::var("GLANCE_TEST_WORDS").unwrap_or_else(|_| "glance".into()).split_whitespace().map(str::to_lowercase).collect();
        let begun = std::time::Instant::now();
        let found = super::holding(&words);
        println!("{:?} in {:?}", found.as_ref().map(|found| found.len()), begun.elapsed());
        for path in found.iter().flatten().take(10) {
            println!("  {path}");
        }
    }
}
