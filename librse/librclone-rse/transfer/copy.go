// Package transfer registers the rc calls rse/copy and rse/chunkable: copies and moves
// onto the targets librse does not write to itself, such as a bucket, which nothing can
// be appended to. Each file is copied by rclone, whole or, when asked to, in chunks that
// are sent again on their own when they fail (chunked.go).
//
// Directory copies leave out the partial files of librse's own copies, and rsync's
// partial directories.
package transfer

import (
	"context"
	"errors"
	"fmt"
	"path"
	"slices"
	"strings"
	"sync"

	"github.com/rclone/rclone/fs"
	"github.com/rclone/rclone/fs/accounting"
	"github.com/rclone/rclone/fs/filter"
	"github.com/rclone/rclone/fs/operations"
	"github.com/rclone/rclone/fs/rc"
	"github.com/rclone/rclone/fs/walk"
)

// PartialSuffix ends the name librse writes a file under until it is complete, unless
// the call names another (partialSuffix). rsync keeps its partial files in a directory
// of this name.
const PartialSuffix = ".rse-partial"

func init() {
	rc.Add(rc.Call{
		Path:  "rse/copy",
		Fn:    rcCopy,
		Title: "Copy or move a file or a directory, in chunks when asked to",
		Help: `This takes the following parameters:

- srcFs - a remote name string e.g. "drive:" for the source
- srcRemote - a path within that remote e.g. "file.txt"; "" for the root of a directory
- dstFs - a remote name string e.g. "drive2:" for the destination
- dstRemote - a path within that remote; for a file, "" takes srcRemote
- isDir - true to copy the directory srcRemote and everything in it
- move - true to move instead of copy, deleting the emptied source directories
- checksum - true to compare files by checksum rather than size and modification time
- createEmptySrcDirs - true to create empty source directories on the destination
- chunked - true to send each file larger than chunkSize in chunks, where the
  destination can put a file together from chunks (a multipart upload, as on S3): each
  chunk is sent again on its own when it fails, and the destination puts the file
  together once all have arrived
- chunkSize - the chunk size in bytes (default 64 MiB); the destination may take another
- chunkRetries - how many more times a failed chunk is sent (default 0)
- chunkDelayMs - how long the first retry of a chunk waits, in milliseconds (default 2000)
- chunkBackoff - true to double the wait of each further retry, up to 5 minutes (default true)
- partialSuffix - what ends the name of a file librse has not completed (default
  ".rse-partial"): letters, digits, ".", "_" and "-"

Files that are already the same on the destination are skipped. A directory copy leaves
out files whose names end in partialSuffix and directories named so (rsync's), whoever
made them. Run with _async=true and stop with job/stop as any other job; core/stats for
its group reports its progress.
`,
	})
	rc.Add(rc.Call{
		Path:  "rse/chunkable",
		Fn:    rcChunkable,
		Title: "Whether rse/copy can send files to dstFs in chunks",
		Help: `This takes the following parameters:

- dstFs - a remote name string for the destination

Returns:

- chunkable - true when rse/copy with chunked=true sends files to dstFs in chunks
`,
	})
}

// optionalBool reads a boolean parameter that defaults to false.
func optionalBool(in rc.Params, name string) (bool, error) {
	b, err := in.GetBool(name)
	if rc.IsErrParamNotFound(err) {
		return false, nil
	}
	return b, err
}

// optionalString reads a string parameter that defaults to "".
func optionalString(in rc.Params, name string) (string, error) {
	s, err := in.GetString(name)
	if rc.IsErrParamNotFound(err) {
		return "", nil
	}
	return s, err
}

func rcChunkable(ctx context.Context, in rc.Params) (rc.Params, error) {
	f, err := rc.GetFsNamed(ctx, in, "dstFs")
	if err != nil {
		return nil, err
	}
	return rc.Params{"chunkable": chunkable(f)}, nil
}

// job is one rse/copy call.
type job struct {
	fsrc, fdst fs.Fs
	// partial ends the names of partial files; "" for PartialSuffix.
	partial string
	// chunks says how to send files in chunks; nil sends them whole.
	chunks             *chunking
	move               bool
	createEmptySrcDirs bool
}

func rcCopy(ctx context.Context, in rc.Params) (rc.Params, error) {
	var j job
	var err error
	if j.fsrc, err = rc.GetFsNamed(ctx, in, "srcFs"); err != nil {
		return nil, err
	}
	if j.fdst, err = rc.GetFsNamed(ctx, in, "dstFs"); err != nil {
		return nil, err
	}
	srcRemote, err := optionalString(in, "srcRemote")
	if err != nil {
		return nil, err
	}
	dstRemote, err := optionalString(in, "dstRemote")
	if err != nil {
		return nil, err
	}
	var isDir, checksum bool
	for name, p := range map[string]*bool{
		"isDir":              &isDir,
		"move":               &j.move,
		"checksum":           &checksum,
		"createEmptySrcDirs": &j.createEmptySrcDirs,
	} {
		if *p, err = optionalBool(in, name); err != nil {
			return nil, err
		}
	}
	if j.partial, err = optionalString(in, "partialSuffix"); err != nil {
		return nil, err
	}
	if j.partial != "" && !validSuffix(j.partial) {
		return nil, rc.NewErrParamInvalid(errors.New("`partialSuffix` is not a plain name"))
	}
	if j.chunks, err = chunkingParams(in); err != nil {
		return nil, err
	}
	if checksum {
		var ci *fs.ConfigInfo
		ctx, ci = fs.AddConfig(ctx)
		ci.CheckSum = true
	}
	if isDir {
		return nil, j.dir(ctx, srcRemote, dstRemote)
	}
	if srcRemote == "" {
		return nil, rc.NewErrParamInvalid(errors.New("`srcRemote` names no file"))
	}
	if dstRemote == "" {
		dstRemote = srcRemote
	}
	src, err := j.fsrc.NewObject(ctx, srcRemote)
	if err != nil {
		return nil, err
	}
	return nil, j.file(ctx, dstRemote, src)
}

// dir copies or moves the directory srcDir of fsrc to dstDir of fdst.
func (j *job) dir(ctx context.Context, srcDir, dstDir string) error {
	ci := fs.GetConfig(ctx)
	if j.move && operations.SameConfig(j.fsrc, j.fdst) && filter.GetConfig(ctx).InActive() {
		if doDirMove := j.fdst.Features().DirMove; doDirMove != nil {
			err := doDirMove(ctx, j.fsrc, srcDir, dstDir)
			switch {
			case err == nil:
				fs.Infof(j.fdst, "Server side directory move succeeded")
				return nil
			case !errors.Is(err, fs.ErrorCantDirMove) && !errors.Is(err, fs.ErrorDirExists):
				return err
			}
			fs.Infof(j.fdst, "Server side directory move failed - moving files: %v", err)
		}
	}

	var files []fs.Object
	var dirs []string
	err := walk.ListR(ctx, j.fsrc, srcDir, false, ci.MaxDepth, walk.ListAll, func(entries fs.DirEntries) error {
		for _, entry := range entries {
			switch x := entry.(type) {
			case fs.Object:
				if !strings.HasSuffix(x.Remote(), j.suffix()) && !j.inPartialDir(x.Remote()) {
					files = append(files, x)
				}
			case fs.Directory:
				if !j.inPartialDir(x.Remote()) {
					dirs = append(dirs, x.Remote())
				}
			}
		}
		return nil
	})
	if err != nil {
		return err
	}
	// The remote of an entry under `srcDir`, on the destination.
	target := func(remote string) string {
		if srcDir != "" {
			remote = strings.TrimPrefix(remote, srcDir+"/")
		}
		return path.Join(dstDir, remote)
	}
	// The total is known from here on, so the job shows how far it is while the
	// directories are made too.
	var bytes int64
	for _, f := range files {
		bytes += max(f.Size(), 0)
	}
	accounting.Stats(ctx).SetTransferQueue(len(files), bytes)
	if err := j.fdst.Mkdir(ctx, dstDir); err != nil {
		return err
	}
	slices.Sort(dirs)
	if j.createEmptySrcDirs {
		if err := j.mkdirs(ctx, emptyDirs(dirs, files), target); err != nil {
			return err
		}
	}

	errs := j.files(ctx, files, target)
	if err := ctx.Err(); err != nil {
		return err
	}
	if len(errs) > 0 {
		if len(errs) == 1 {
			return errs[0]
		}
		return fmt.Errorf("%d files failed, the first: %w", len(errs), errs[0])
	}
	if j.move {
		// Deepest first; any that is not empty stays.
		for _, d := range slices.Backward(dirs) {
			if err := operations.TryRmdir(ctx, j.fsrc, d); err != nil {
				fs.Debugf(fs.LogDirName(j.fsrc, d), "Failed to Rmdir: %v", err)
			}
		}
	}
	return nil
}

// emptyDirs returns those of dirs, sorted, that hold neither one of files nor another
// of dirs: the others are made as the parents of what they hold.
func emptyDirs(dirs []string, files []fs.Object) []string {
	holds := make(map[string]bool, len(dirs))
	for _, d := range dirs {
		holds[path.Dir(d)] = true
	}
	for _, f := range files {
		holds[path.Dir(f.Remote())] = true
	}
	var empty []string
	for _, d := range dirs {
		if !holds[d] {
			empty = append(empty, d)
		}
	}
	return empty
}

// mkdirs makes the directories dirs on the destination, as many at once as rclone's
// checkers setting says, and returns the first error.
func (j *job) mkdirs(ctx context.Context, dirs []string, target func(string) string) error {
	todo := make(chan string)
	var once sync.Once
	var first error
	var wg sync.WaitGroup
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	for range max(min(fs.GetConfig(ctx).Checkers, len(dirs)), 1) {
		wg.Go(func() {
			for d := range todo {
				if err := j.fdst.Mkdir(ctx, target(d)); err != nil {
					once.Do(func() { first = err; cancel() })
				}
			}
		})
	}
feed:
	for _, d := range dirs {
		select {
		case todo <- d:
		case <-ctx.Done():
			break feed
		}
	}
	close(todo)
	wg.Wait()
	return first
}

// inPartialDir says whether remote is, or is in, a directory named as partial files end:
// where rsync keeps its partial files.
func (j *job) inPartialDir(remote string) bool {
	return slices.Contains(strings.Split(remote, "/"), j.suffix())
}

// files copies or moves files to their target remotes, as many at once as rclone's
// transfers setting says, and returns the errors.
func (j *job) files(ctx context.Context, files []fs.Object, target func(string) string) []error {
	stats := accounting.Stats(ctx)
	var mu sync.Mutex
	var errs []error
	queued, queuedBytes := len(files), int64(0)
	for _, f := range files {
		queuedBytes += max(f.Size(), 0)
	}
	stats.SetTransferQueue(queued, queuedBytes)
	defer stats.SetTransferQueue(0, 0)

	todo := make(chan fs.Object)
	var wg sync.WaitGroup
	for range max(fs.GetConfig(ctx).Transfers, 1) {
		wg.Go(func() {
			for f := range todo {
				mu.Lock()
				queued, queuedBytes = queued-1, queuedBytes-max(f.Size(), 0)
				stats.SetTransferQueue(queued, queuedBytes)
				mu.Unlock()
				if err := j.file(ctx, target(f.Remote()), f); err != nil {
					fs.Errorf(f, "rse: %v", err)
					mu.Lock()
					errs = append(errs, err)
					mu.Unlock()
				}
			}
		})
	}
feed:
	for _, f := range files {
		select {
		case todo <- f:
		case <-ctx.Done():
			break feed
		}
	}
	close(todo)
	wg.Wait()
	return errs
}

// file copies or moves src to remote on fdst, unless the file there is the same.
func (j *job) file(ctx context.Context, remote string, src fs.Object) error {
	dst, err := j.fdst.NewObject(ctx, remote)
	if errors.Is(err, fs.ErrorObjectNotFound) {
		dst = nil
	} else if err != nil {
		return err
	}
	if dst != nil && operations.SameObject(src, dst) {
		fs.Debugf(src, "already at its target")
		return nil
	}
	if dst != nil && !operations.NeedTransfer(ctx, dst, src) {
		if j.move {
			return operations.DeleteFile(ctx, src)
		}
		return nil
	}
	// A large file goes in chunks when asked to, unless the target can copy it itself.
	if j.chunks != nil && src.Size() > j.chunks.size && chunkable(j.fdst) &&
		!operations.SameConfig(src.Fs(), j.fdst) {
		if err := j.chunkedCopy(ctx, remote, src); err != nil {
			return err
		}
		if j.move {
			return operations.DeleteFile(ctx, src)
		}
		return nil
	}
	if j.move {
		_, err = operations.Move(ctx, j.fdst, dst, remote, src)
	} else {
		_, err = operations.Copy(ctx, j.fdst, dst, remote, src)
	}
	return err
}

// suffix ends the name a file is written under until it is complete.
func (j *job) suffix() string {
	if j.partial == "" {
		return PartialSuffix
	}
	return j.partial
}

// validSuffix says whether s can end the names of partial files: one path component of
// ASCII letters, digits, ".", "_" and "-", as the Rust side takes.
func validSuffix(s string) bool {
	if s == "" || s == "." || s == ".." {
		return false
	}
	for _, c := range s {
		switch {
		case c >= 'a' && c <= 'z', c >= 'A' && c <= 'Z', c >= '0' && c <= '9', c == '.', c == '_', c == '-':
		default:
			return false
		}
	}
	return true
}
