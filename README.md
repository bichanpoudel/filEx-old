# filEx

filEx is a fast file manager for Windows 11, written in Rust. It can stand in for File Explorer: folders, drives and Win+E open in it.

- **Folder sizes** are worked out by themselves and shown in the list.
- **Clean up** in the sidebar: large files, old downloads, duplicates, space by file type, and a disk map. Nothing is selected for you, and files go to the Recycle Bin only after you confirm.
- Tabs, two panes, archives that open like folders, and a preview on Space.
- It never updates itself. The fast search index is off until you turn it on.

## Build

You need Rust and the Visual Studio C++ build tools.

```
cargo build --release --locked -p rf-app -p rf-dialog -p rf-shellguard -p rf-elevate -p rf-launcher
```

The program is `target/release/filex.exe`.

## Credits and license

filEx is a personal build based on the open-source file manager by [Özer Güzel (Gelen Medya)](https://github.com/gelenmedya), who wrote most of this code. It is not his official app: please report problems with filEx here, not to him.

MIT License, see [LICENSE](LICENSE).
