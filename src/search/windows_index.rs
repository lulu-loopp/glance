//! The files Windows Search says hold the words, where it keeps what files hold (its service running): only to have
//! them read first, never as what is found. It keeps only the folders it is set to (the user's own, as it is set up),
//! may be behind what was written since, and meets words as its word breaker cuts the text (a word within another, or
//! Chinese cut otherwise, it does not meet): what a file holds is what Glance reads of it.

use std::collections::HashSet;

/// How many files it is asked for at most.
const MOST: usize = 5000;

/// The paths (folded) of the files Windows Search says hold every one of `words` (as words, or the starts of words),
/// as many as `MOST`. None where it cannot be asked.
pub(super) fn holding(words: &[String]) -> Option<HashSet<String>> {
    use windows::core::{Interface, HSTRING, IUnknown, GUID};
    use windows::Win32::System::Com::{CLSIDFromProgID, CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::System::Search::*;
    // (DBGUID_DEFAULT: the command's dialect, the provider's own.)
    const DIALECT: GUID = GUID::from_u128(0xC8B521FB_5CF3_11CE_ADE5_00AA0044773D);
    if words.is_empty() {
        return None;
    }
    let met: Vec<String> = words.iter().map(|word| format!("CONTAINS(System.Search.Contents, '\"{}*\"')", word.replace(['"', '*'], " ").replace('\'', "''").trim())).collect();
    let sql = format!("SELECT TOP {MOST} System.ItemPathDisplay FROM SystemIndex WHERE SCOPE='file:' AND {}", met.join(" AND "));
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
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

#[cfg(test)]
mod tests {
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
