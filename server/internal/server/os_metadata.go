package server

import (
	"slices"
	"strings"
)

// Operating systems leave their own files in the folders people browse:
// macOS's Finder and Spotlight, Windows's Explorer and KDE's Dolphin. They
// are no part of a skill, whatever their size or executable bit, so a skill's
// comparisons, downloads and served files leave them out. Uploads that
// contain them are still accepted, and stored revisions keep them.
//
// Keep these names in sync with OS_METADATA_FOLDERS, OS_METADATA_FILES and
// OS_METADATA_PREFIX in apps/mac/src-tauri/crates/orka-core/src/paths.rs in
// quaylabshq/orka, where the app and the thencee CLI skip them. A test on each
// side pins its list to the same table.
var (
	// osMetadataFolders are folders whose whole contents are metadata.
	osMetadataFolders = []string{"__MACOSX", ".Spotlight-V100", ".Trashes", ".fseventsd"}
	// osMetadataFiles are metadata files, by their exact name. Icon\r holds
	// a folder's custom icon on macOS.
	osMetadataFiles = []string{".DS_Store", "Icon\r", "Thumbs.db", "ehthumbs.db", "desktop.ini", ".directory"}
)

// osMetadataPrefix starts the name of each of macOS's AppleDouble files,
// which hold another file's metadata on volumes without extended attributes.
const osMetadataPrefix = "._"

// osMetadata says whether a skill file is operating-system metadata: a file
// named exactly as one of osMetadataFiles or starting with osMetadataPrefix,
// or any file in a folder of osMetadataFolders. Names match in exact case.
func osMetadata(filePath string) bool {
	parts := strings.Split(filePath, "/")
	name := parts[len(parts)-1]
	return slices.Contains(osMetadataFiles, name) || strings.HasPrefix(name, osMetadataPrefix) ||
		slices.ContainsFunc(parts[:len(parts)-1], func(folder string) bool { return slices.Contains(osMetadataFolders, folder) })
}

// withoutOSMetadata is a skill manifest without its metadata files.
func withoutOSMetadata(files []any) []any {
	return slices.DeleteFunc(slices.Clone(files), func(file any) bool { return osMetadata(text(field(file, "path"))) })
}
