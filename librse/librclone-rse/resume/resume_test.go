package resume

import (
	"bytes"
	"context"
	"crypto/rand"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/pkg/sftp"
	"github.com/rclone/rclone/fs"
	"github.com/rclone/rclone/fs/accounting"
	"github.com/rclone/rclone/fs/rc"
	"github.com/rclone/rclone/fs/rc/jobs"
	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"

	_ "github.com/rclone/rclone/backend/memory"
	_ "github.com/rclone/rclone/fs/operations" // core/bwlimit
)

// The test binary is also the ssh command of the sftp remotes: run with
// RSE_FAKE_SSH set, it serves sftp on stdin and stdout for "-s sftp", and runs any other
// command with sh, in the directory RSE_FAKE_SSH_HOME, which stands for the login
// directory.
func TestMain(m *testing.M) {
	if os.Getenv("RSE_FAKE_SSH") != "" {
		os.Exit(fakeSSH(os.Args[1:]))
	}
	accounting.Start(context.Background())
	os.Exit(m.Run())
}

func fakeSSH(args []string) int {
	if err := os.Chdir(os.Getenv("RSE_FAKE_SSH_HOME")); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 255
	}
	if len(args) >= 2 && args[len(args)-2] == "-s" {
		server, err := sftp.NewServer(struct {
			io.Reader
			io.WriteCloser
		}{os.Stdin, os.Stdout})
		if err == nil {
			err = server.Serve()
		}
		if err != nil && err != io.EOF {
			fmt.Fprintln(os.Stderr, err)
			return 1
		}
		return 0
	}
	command := args[len(args)-1]
	if log := os.Getenv("RSE_FAKE_SSH_LOG"); log != "" {
		if f, err := os.OpenFile(log, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600); err == nil {
			fmt.Fprintln(f, strings.ReplaceAll(command, "\n", " "))
			_ = f.Close()
		}
	}
	// A server whose login shell runs nothing as sh would.
	if os.Getenv("RSE_FAKE_SSH_NO_SH") != "" && strings.HasPrefix(command, "exec /bin/sh") {
		return 127
	}
	// In place of cp, one that says it runs, waits to be ended, and says so.
	if mark := os.Getenv("RSE_FAKE_SSH_SLOW_CP"); mark != "" {
		slow := fmt.Sprintf(`trap "touch %s/cp-ended; exit 143" TERM; touch %s; while :; do sleep 0.05; done`,
			filepath.Dir(mark), mark)
		command = strings.Replace(command, `rm -f -- "$d" && exec cp -p -- "$s" "$d"`, slow, 1)
	}
	cmd := exec.Command("sh", "-c", command)
	cmd.Stdin, cmd.Stdout, cmd.Stderr = os.Stdin, os.Stdout, os.Stderr
	if err := cmd.Run(); err != nil {
		if exit, ok := err.(*exec.ExitError); ok {
			return exit.ExitCode()
		}
		return 255
	}
	return 0
}

// sftpRemote is an sftp fs string for dir through the fake ssh, which logs in to home.
func sftpRemote(t *testing.T, home, dir string) string {
	exe, err := os.Executable()
	require.NoError(t, err)
	t.Setenv("RSE_FAKE_SSH", "1")
	t.Setenv("RSE_FAKE_SSH_HOME", home)
	return fmt.Sprintf(":sftp,ssh='%s':%s", exe, dir)
}

var groups int

// call runs an rc method as a job of its own and returns the bytes it transferred.
func call(t *testing.T, method string, in rc.Params) (int64, error) {
	t.Helper()
	groups++
	group := fmt.Sprintf("test/%d", groups)
	in["_group"] = group
	_, _, err := jobs.NewJob(context.Background(), rc.Calls.Get(method).Fn, in)
	return accounting.StatsGroup(context.Background(), group).GetBytes(), err
}

func randomFile(t *testing.T, name string, size int) []byte {
	t.Helper()
	data := make([]byte, size)
	_, _ = rand.Read(data)
	require.NoError(t, os.MkdirAll(filepath.Dir(name), 0o755))
	require.NoError(t, os.WriteFile(name, data, 0o644))
	return data
}

func copyParams(srcFs, srcRemote, dstFs, dstRemote string) rc.Params {
	return rc.Params{"srcFs": srcFs, "srcRemote": srcRemote, "dstFs": dstFs, "dstRemote": dstRemote}
}

func assertFile(t *testing.T, name string, want []byte) {
	t.Helper()
	got, err := os.ReadFile(name)
	require.NoError(t, err)
	assert.True(t, bytes.Equal(got, want), "%s differs", name)
	assert.NoFileExists(t, name+PartialSuffix)
}

const mib = 1024 * 1024

// leavePartial writes data as the partial file of target, as a stopped copy of src
// leaves it: with src's modification time.
func leavePartial(t *testing.T, target string, data []byte, src string) {
	t.Helper()
	stat, err := os.Stat(src)
	require.NoError(t, err)
	leavePartialAt(t, target, data, stat.ModTime())
}

// leavePartialAt writes data as the partial file of target, with modification time at.
func leavePartialAt(t *testing.T, target string, data []byte, at time.Time) {
	t.Helper()
	require.NoError(t, os.MkdirAll(filepath.Dir(target), 0o755))
	require.NoError(t, os.WriteFile(target+PartialSuffix, data, 0o644))
	require.NoError(t, os.Chtimes(target+PartialSuffix, at, at))
}

// A partial file is resumed only while its source keeps the time it had: one changed
// since, before the end that is compared, is copied again, as is a partial file with
// the time of its last write, which a crash leaves.
func TestChangedSourceStartsOver(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	name := filepath.Join(src, "big")
	data := randomFile(t, name, 4*mib)
	leavePartial(t, filepath.Join(dst, "big"), data[:3*mib], name)
	data[100] ^= 1
	require.NoError(t, os.WriteFile(name, data, 0o644))
	later := time.Now().Add(time.Hour)
	require.NoError(t, os.Chtimes(name, later, later))
	n, err := call(t, "rse/copy", copyParams(src, "big", dst, "big"))
	require.NoError(t, err)
	assert.Equal(t, int64(4*mib), n)
	assertFile(t, filepath.Join(dst, "big"), data)

	require.NoError(t, os.WriteFile(filepath.Join(dst, "big"+PartialSuffix), data[:3*mib], 0o644))
	require.NoError(t, os.Remove(filepath.Join(dst, "big")))
	n, err = call(t, "rse/copy", copyParams(src, "big", dst, "big"))
	require.NoError(t, err)
	assert.Equal(t, int64(4*mib), n)
	assertFile(t, filepath.Join(dst, "big"), data)
}

// A partial file that is a link, or anything but a regular file, is never written
// through: the copy fails, and what it points to stays as it was.
func TestLinkedPartialIsRefused(t *testing.T) {
	src, home := t.TempDir(), t.TempDir()
	randomFile(t, filepath.Join(src, "f"), 1000)
	outside := filepath.Join(t.TempDir(), "outside")
	require.NoError(t, os.WriteFile(outside, []byte("keep me"), 0o644))
	require.NoError(t, os.Symlink(outside, filepath.Join(home, "f"+PartialSuffix)))
	require.NoError(t, os.Mkdir(filepath.Join(home, "d"+PartialSuffix), 0o755))
	randomFile(t, filepath.Join(src, "d"), 1000)
	for name, dst := range map[string]string{"local": home, "sftp": sftpRemote(t, home, home)} {
		for _, file := range []string{"f", "d"} {
			_, err := call(t, "rse/copy", copyParams(src, file, dst, file))
			require.Error(t, err, name)
			assert.Contains(t, err.Error(), "not a regular file", name)
		}
		kept, err := os.ReadFile(outside)
		require.NoError(t, err)
		assert.Equal(t, "keep me", string(kept), name)
	}
}

func TestLocalResumesAPrefix(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	data := randomFile(t, filepath.Join(src, "big"), 5*mib)
	leavePartial(t, filepath.Join(dst, "big"), data[:3*mib], filepath.Join(src, "big"))

	n, err := call(t, "rse/copy", copyParams(src, "big", dst, "big"))
	require.NoError(t, err)
	assert.Equal(t, int64(2*mib), n)
	assertFile(t, filepath.Join(dst, "big"), data)
}

// A call that names another suffix resumes the partial file of that name, leaves one of
// the default name alone, and takes no suffix that is not a plain name.
func TestPartialSuffixIsTheCallers(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	name := filepath.Join(src, "big")
	data := randomFile(t, name, 4*mib)
	stat, err := os.Stat(name)
	require.NoError(t, err)
	theirs := filepath.Join(dst, "big.zap-partial")
	require.NoError(t, os.WriteFile(theirs, data[:3*mib], 0o644))
	require.NoError(t, os.Chtimes(theirs, stat.ModTime(), stat.ModTime()))
	leavePartial(t, filepath.Join(dst, "big"), data[:mib], name)
	in := copyParams(src, "big", dst, "big")
	in["partialSuffix"] = ".zap-partial"
	n, err := call(t, "rse/copy", in)
	require.NoError(t, err)
	assert.Equal(t, int64(mib), n, "only what the partial file lacked is sent")
	got, err := os.ReadFile(filepath.Join(dst, "big"))
	require.NoError(t, err)
	assert.True(t, bytes.Equal(data, got), "the file is whole")
	assert.NoFileExists(t, theirs)
	assert.FileExists(t, filepath.Join(dst, "big"+PartialSuffix))
	in["partialSuffix"] = "a/b"
	_, err = call(t, "rse/copy", in)
	require.Error(t, err)
}

func TestLocalStartsOverWhenThePartialDiffers(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	data := randomFile(t, filepath.Join(src, "big"), 3*mib)
	randomFile(t, filepath.Join(dst, "big"+PartialSuffix), 2*mib)

	n, err := call(t, "rse/copy", copyParams(src, "big", dst, "big"))
	require.NoError(t, err)
	assert.Equal(t, int64(3*mib), n)
	assertFile(t, filepath.Join(dst, "big"), data)

	// Longer than the source: also started over.
	randomFile(t, filepath.Join(src, "small"), 1000)
	big := append(bytes.Clone(data), 1)
	require.NoError(t, os.WriteFile(filepath.Join(dst, "small"+PartialSuffix), big, 0o644))
	n, err = call(t, "rse/copy", copyParams(src, "small", dst, ""))
	require.NoError(t, err)
	assert.Equal(t, int64(1000), n)
}

// A partial file whose end matches but whose middle does not fails the check of the
// finished file, which is then copied again from the start.
func TestCorruptPartialIsCopiedAgain(t *testing.T) {
	src, home := t.TempDir(), t.TempDir()
	data := randomFile(t, filepath.Join(src, "big"), 5*mib)
	bad := bytes.Clone(data[:4*mib])
	bad[100] ^= 1
	for name, dst := range map[string]string{"local": home, "sftp": sftpRemote(t, home, home)} {
		leavePartial(t, filepath.Join(home, "big"), bad, filepath.Join(src, "big"))
		n, err := call(t, "rse/copy", copyParams(src, "big", dst, "big"))
		require.NoError(t, err, name)
		assert.Greater(t, n, int64(len(data)), name)
		assertFile(t, filepath.Join(home, "big"), data)
		require.NoError(t, os.Remove(filepath.Join(home, "big")))
	}
}

func TestIdenticalFilesAreSkipped(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	data := randomFile(t, filepath.Join(src, "f"), 100*1024)
	n, err := call(t, "rse/copy", copyParams(src, "f", dst, "f"))
	require.NoError(t, err)
	assert.Equal(t, int64(len(data)), n)

	n, err = call(t, "rse/copy", copyParams(src, "f", dst, "f"))
	require.NoError(t, err)
	assert.Zero(t, n, "same size and time")

	// Same size and time, other content: only a checksum tells.
	stat, err := os.Stat(filepath.Join(dst, "f"))
	require.NoError(t, err)
	randomFile(t, filepath.Join(dst, "f"), len(data))
	require.NoError(t, os.Chtimes(filepath.Join(dst, "f"), stat.ModTime(), stat.ModTime()))
	n, err = call(t, "rse/copy", copyParams(src, "f", dst, "f"))
	require.NoError(t, err)
	assert.Zero(t, n)
	in := copyParams(src, "f", dst, "f")
	in["checksum"] = true
	n, err = call(t, "rse/copy", in)
	require.NoError(t, err)
	assert.Equal(t, int64(len(data)), n)
	assertFile(t, filepath.Join(dst, "f"), data)
}

func setBwlimit(t *testing.T, rate string) {
	t.Helper()
	_, err := rc.Calls.Get("core/bwlimit").Fn(context.Background(), rc.Params{"rate": rate})
	require.NoError(t, err)
}

func TestStoppedJobLeavesThePartial(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	data := randomFile(t, filepath.Join(src, "big"), 4*mib)
	setBwlimit(t, "1M")
	t.Cleanup(func() { setBwlimit(t, "off") })
	// Not as a reflink (macOS APFS, Linux btrfs, Linux XFS, etc.), which rclone makes of a
	// copy on one disk where it can: a reflink is not limited, and leaves no partial file.
	in := copyParams(src, "big", ":local,no_clone=true:"+dst, "big")
	in["_async"] = true
	job, _, err := jobs.NewJob(context.Background(), rc.Calls.Get("rse/copy").Fn, in)
	require.NoError(t, err)
	time.Sleep(1500 * time.Millisecond)
	stats, err := rc.Calls.Get("core/stats").Fn(context.Background(), rc.Params{"group": job.Group})
	require.NoError(t, err)
	assert.Positive(t, stats["bytes"])
	assert.Equal(t, int64(len(data)), stats["totalBytes"])
	assert.Len(t, stats["transferring"], 1)
	job.Stop()
	var status rc.Params
	require.Eventually(t, func() bool {
		status, err = rc.Calls.Get("job/status").Fn(context.Background(), rc.Params{"jobid": job.ID})
		return err == nil && status["finished"] == true
	}, 10*time.Second, 20*time.Millisecond)
	assert.Equal(t, false, status["success"])
	part, err := os.ReadFile(filepath.Join(dst, "big"+PartialSuffix))
	require.NoError(t, err)
	assert.NotEmpty(t, part)
	assert.Less(t, len(part), len(data))
	assert.True(t, bytes.Equal(part, data[:len(part)]))
	assert.NoFileExists(t, filepath.Join(dst, "big"))
	srcStat, err := os.Stat(filepath.Join(src, "big"))
	require.NoError(t, err)
	partStat, err := os.Stat(filepath.Join(dst, "big"+PartialSuffix))
	require.NoError(t, err)
	assert.True(t, srcStat.ModTime().Equal(partStat.ModTime()), "marked with the source's time")

	setBwlimit(t, "off")
	n, err := call(t, "rse/copy", copyParams(src, "big", dst, "big"))
	require.NoError(t, err)
	assert.Equal(t, int64(len(data)-len(part)), n)
	assertFile(t, filepath.Join(dst, "big"), data)
}

func TestUploadToSftpResumes(t *testing.T) {
	src, home := t.TempDir(), t.TempDir()
	// Relative to the login directory, as rclone's sftp backend has it.
	remote := sftpRemote(t, home, "up")
	data := randomFile(t, filepath.Join(src, "big"), 5*mib)
	require.NoError(t, os.MkdirAll(filepath.Join(home, "up", "in"), 0o755))
	leavePartial(t, filepath.Join(home, "up", "in", "big"), data[:4*mib], filepath.Join(src, "big"))

	n, err := call(t, "rse/copy", copyParams(src, "big", remote, "in/big"))
	require.NoError(t, err)
	// Resumed 2 MiB before the end of the partial file: the concurrent writes' slack.
	assert.Equal(t, int64(3*mib), n)
	assertFile(t, filepath.Join(home, "up", "in", "big"), data)

	// A new file, into a new directory.
	n, err = call(t, "rse/copy", copyParams(src, "big", remote, "new/dir/big"))
	require.NoError(t, err)
	assert.Equal(t, int64(len(data)), n)
	assertFile(t, filepath.Join(home, "up", "new", "dir", "big"), data)
}

func TestDownloadFromSftpResumes(t *testing.T) {
	home, dst := t.TempDir(), t.TempDir()
	data := randomFile(t, filepath.Join(home, "srv", "big"), 3*mib)
	// As a stopped job marks it: sftp gives times to the second.
	stat, err := os.Stat(filepath.Join(home, "srv", "big"))
	require.NoError(t, err)
	leavePartialAt(t, filepath.Join(dst, "big"), data[:mib], stat.ModTime().Truncate(time.Second))

	n, err := call(t, "rse/copy", copyParams(sftpRemote(t, home, filepath.Join(home, "srv")), "big", dst, "big"))
	require.NoError(t, err)
	assert.Equal(t, int64(2*mib), n)
	assertFile(t, filepath.Join(dst, "big"), data)
}

// An empty file has nothing to resume: it is copied, or moved, as rclone does, to
// the local disk and over sftp alike.
func TestEmptyFiles(t *testing.T) {
	src, dst, home := t.TempDir(), t.TempDir(), t.TempDir()
	randomFile(t, filepath.Join(src, "empty"), 0)
	_, err := call(t, "rse/copy", copyParams(src, "empty", dst, "empty"))
	require.NoError(t, err)
	assertFile(t, filepath.Join(dst, "empty"), []byte{})

	// A directory no other test names: rclone keeps the connection of an fs string.
	require.NoError(t, os.MkdirAll(filepath.Join(home, "empty"), 0o755))
	_, err = call(t, "rse/copy", copyParams(src, "empty", sftpRemote(t, home, "empty"), "empty"))
	require.NoError(t, err)
	assertFile(t, filepath.Join(home, "empty", "empty"), []byte{})

	in := copyParams(src, "empty", dst, "moved")
	in["move"] = true
	_, err = call(t, "rse/copy", in)
	require.NoError(t, err)
	assertFile(t, filepath.Join(dst, "moved"), []byte{})
	assert.NoFileExists(t, filepath.Join(src, "empty"))
}

func TestOtherTargetsCopyWithRclone(t *testing.T) {
	src := t.TempDir()
	randomFile(t, filepath.Join(src, "f"), 1000)
	n, err := call(t, "rse/copy", copyParams(src, "f", ":memory:bucket", "f"))
	require.NoError(t, err)
	assert.Equal(t, int64(1000), n)
}

func TestDirectories(t *testing.T) {
	src, home := t.TempDir(), t.TempDir()
	a := randomFile(t, filepath.Join(src, "d", "a"), 1000)
	b := randomFile(t, filepath.Join(src, "d", "sub", "b"), 2000)
	randomFile(t, filepath.Join(src, "d", "sub", "c"+PartialSuffix), 10)
	// rsync's partial directory, and a file of the user's own in one.
	randomFile(t, filepath.Join(src, "d", PartialSuffix, "a"), 10)
	randomFile(t, filepath.Join(src, "d", "sub", PartialSuffix, "x", "y"), 10)
	require.NoError(t, os.MkdirAll(filepath.Join(src, "d", "empty"), 0o755))
	// Directories that hold only empty directories, or only what is left out.
	for i := range 20 {
		require.NoError(t, os.MkdirAll(filepath.Join(src, "d", "deep", fmt.Sprint(i), "empty"), 0o755))
	}
	randomFile(t, filepath.Join(src, "d", "left", "c"+PartialSuffix), 10)

	// Copy to the local disk, with empty directories.
	dst := t.TempDir()
	in := rc.Params{"srcFs": filepath.Join(src, "d"), "dstFs": filepath.Join(dst, "d"), "isDir": true, "createEmptySrcDirs": true}
	n, err := call(t, "rse/copy", in)
	require.NoError(t, err)
	assert.Equal(t, int64(3000), n)
	assertFile(t, filepath.Join(dst, "d", "a"), a)
	assertFile(t, filepath.Join(dst, "d", "sub", "b"), b)
	assert.NoFileExists(t, filepath.Join(dst, "d", "sub", "c"+PartialSuffix), "partial files are not copied")
	assert.NoDirExists(t, filepath.Join(dst, "d", PartialSuffix))
	assert.NoDirExists(t, filepath.Join(dst, "d", "sub", PartialSuffix))
	assert.DirExists(t, filepath.Join(dst, "d", "empty"))
	for i := range 20 {
		assert.DirExists(t, filepath.Join(dst, "d", "deep", fmt.Sprint(i), "empty"))
	}
	assert.DirExists(t, filepath.Join(dst, "d", "left"))

	// Move to sftp, addressed by a remote within the fs: the emptied directories go,
	// all but the partial file's and the root.
	remote := sftpRemote(t, home, home)
	in = rc.Params{"srcFs": src, "srcRemote": "d", "dstFs": remote, "dstRemote": "moved", "isDir": true, "move": true}
	n, err = call(t, "rse/copy", in)
	require.NoError(t, err)
	assert.Equal(t, int64(3000), n)
	assertFile(t, filepath.Join(home, "moved", "a"), a)
	assertFile(t, filepath.Join(home, "moved", "sub", "b"), b)
	assert.NoDirExists(t, filepath.Join(home, "moved", "empty"))
	assert.NoFileExists(t, filepath.Join(src, "d", "a"))
	assert.NoDirExists(t, filepath.Join(src, "d", "empty"))
	assert.FileExists(t, filepath.Join(src, "d", "sub", "c"+PartialSuffix))
	assert.FileExists(t, filepath.Join(src, "d", "sub", PartialSuffix, "x", "y"))
	assert.NoDirExists(t, filepath.Join(home, "moved", PartialSuffix))
}

func TestMoveWithinTheLocalDisk(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	data := randomFile(t, filepath.Join(src, "f"), 1000)
	in := copyParams(src, "f", dst, "g")
	in["move"] = true
	_, err := call(t, "rse/copy", in)
	require.NoError(t, err)
	assertFile(t, filepath.Join(dst, "g"), data)
	assert.NoFileExists(t, filepath.Join(src, "f"))
}

func TestResumable(t *testing.T) {
	for dst, want := range map[string]bool{
		"/tmp":                       true,
		":local:/tmp":                true,
		":sftp,ssh='ssh box':/srv":   true,
		":sftp,host=box:/srv":        false,
		":memory:bucket":             false,
		":sftp,ssh='',host=box:/srv": false,
		":crypt,remote='/tmp':":      false,
	} {
		out, err := rc.Calls.Get("rse/resumable").Fn(context.Background(), rc.Params{"srcFs": "/", "dstFs": dst})
		require.NoError(t, err, dst)
		assert.Equal(t, want, out["resumable"], dst)
		assert.Equal(t, false, out["chunked"], dst)
	}
	_, err := rc.Calls.Get("rse/resumable").Fn(context.Background(), rc.Params{"srcFs": "/", "dstFs": "nosuchremote:"})
	assert.Error(t, err)
}

// The fs strings rclone makes for remotes with parameters of their own name the same
// config as the strings they came from.
func TestTargetForParsedFs(t *testing.T) {
	f, err := fs.NewFs(context.Background(), ":local,encoding=Slash:"+t.TempDir())
	require.NoError(t, err)
	tgt, err := targetFor(f)
	require.NoError(t, err)
	assert.IsType(t, &localTarget{}, tgt)
}

// commandLog makes the fake ssh note each command it runs with sh, and returns them.
func commandLog(t *testing.T) func() []string {
	log := filepath.Join(t.TempDir(), "commands")
	t.Setenv("RSE_FAKE_SSH_LOG", log)
	return func() []string {
		data, _ := os.ReadFile(log)
		return strings.Split(strings.TrimSuffix(string(data), "\n"), "\n")
	}
}

// A copy inside one sftp server is the server's own to make: no byte of the file comes
// through this machine. It merges as any copy does: what is the same is skipped, what
// differs is replaced, and what only the target has stays.
func TestCopyInsideAnSftpServerStaysThere(t *testing.T) {
	home := t.TempDir()
	commands := commandLog(t)
	name := "it's a $HOME `file`\n -rf"
	data := randomFile(t, filepath.Join(home, "from", "dir", name), 3*mib)
	same := randomFile(t, filepath.Join(home, "from", "dir", "sub", "same"), mib)
	require.NoError(t, os.MkdirAll(filepath.Join(home, "to", "dir", "sub"), 0o755))
	// Already there, with the source's time: skipped.
	stat, err := os.Stat(filepath.Join(home, "from", "dir", "sub", "same"))
	require.NoError(t, err)
	require.NoError(t, os.WriteFile(filepath.Join(home, "to", "dir", "sub", "same"), same, 0o644))
	require.NoError(t, os.Chtimes(filepath.Join(home, "to", "dir", "sub", "same"), stat.ModTime(), stat.ModTime()))
	// Different there: replaced. Only there: kept.
	require.NoError(t, os.WriteFile(filepath.Join(home, "to", "dir", name), []byte("old"), 0o644))
	kept := randomFile(t, filepath.Join(home, "to", "dir", "only here"), 10)
	// A partial file is not resumed, nor is a link left in its place written through.
	outside := randomFile(t, filepath.Join(home, "outside"), 10)
	require.NoError(t, os.Symlink(filepath.Join(home, "outside"), filepath.Join(home, "to", "dir", name+PartialSuffix)))

	// Two roots of the one server, one relative to the login directory.
	in := copyParams(sftpRemote(t, home, "from/dir"), "", sftpRemote(t, home, filepath.Join(home, "to", "dir")), "")
	in["isDir"] = true
	n, err := call(t, "rse/copy", in)
	require.NoError(t, err)
	// Counted as transferred, though by the server: the commands below tell how.
	assert.Equal(t, int64(len(data)), n)
	assertFile(t, filepath.Join(home, "to", "dir", name), data)
	assertFile(t, filepath.Join(home, "to", "dir", "sub", "same"), same)
	assertFile(t, filepath.Join(home, "to", "dir", "only here"), kept)
	assertFile(t, filepath.Join(home, "outside"), outside)
	assertFile(t, filepath.Join(home, "from", "dir", name), data)
	from, err := os.Stat(filepath.Join(home, "from", "dir", name))
	require.NoError(t, err)
	to, err := os.Stat(filepath.Join(home, "to", "dir", name))
	require.NoError(t, err)
	assert.True(t, from.ModTime().Truncate(time.Second).Equal(to.ModTime().Truncate(time.Second)))
	copies := 0
	for _, c := range commands() {
		if strings.Contains(c, "exec cp -p") {
			copies++
			// What every login shell passes on unchanged.
			script := strings.TrimSuffix(strings.TrimPrefix(c, "exec /bin/sh -c '"), "'")
			assert.NotContains(t, script, "'")
			assert.NotContains(t, script, "!")
			for _, after := range strings.Split(script, `\`)[1:] {
				assert.Contains(t, "0123456789", after[:1], script)
			}
		}
	}
	assert.Equal(t, 1, copies, "one file differed")
}

// A server without sh copies through this machine, as before.
func TestCopyInsideAServerWithoutShGoesThroughHere(t *testing.T) {
	home := t.TempDir()
	t.Setenv("RSE_FAKE_SSH_NO_SH", "1")
	data := randomFile(t, filepath.Join(home, "plain-from", "big"), mib)
	require.NoError(t, os.Mkdir(filepath.Join(home, "plain-to"), 0o755))
	commands := commandLog(t)
	n, err := call(t, "rse/copy", copyParams(sftpRemote(t, home, "plain-from"), "big", sftpRemote(t, home, "plain-to"), "big"))
	require.NoError(t, err)
	assert.Equal(t, int64(len(data)), n)
	assertFile(t, filepath.Join(home, "plain-to", "big"), data)
	for _, c := range commands() {
		assert.NotContains(t, c, "exec cp -p", "asked once whether it has sh, and no more")
	}
}

// Stopping the job ends the copy on the server.
func TestStoppedCopyInsideAServerEndsThere(t *testing.T) {
	home := t.TempDir()
	randomFile(t, filepath.Join(home, "slow-from", "big"), mib)
	require.NoError(t, os.Mkdir(filepath.Join(home, "slow-to"), 0o755))
	// A cp that never ends by itself.
	t.Setenv("RSE_FAKE_SSH_SLOW_CP", filepath.Join(home, "cp-running"))
	in := copyParams(sftpRemote(t, home, "slow-from"), "big", sftpRemote(t, home, "slow-to"), "big")
	in["_async"] = true
	job, _, err := jobs.NewJob(context.Background(), rc.Calls.Get("rse/copy").Fn, in)
	require.NoError(t, err)
	require.Eventually(t, func() bool {
		_, err := os.Stat(filepath.Join(home, "cp-running"))
		return err == nil
	}, 10*time.Second, 20*time.Millisecond, "cp did not start")
	job.Stop()
	require.Eventually(t, func() bool {
		status, err := rc.Calls.Get("job/status").Fn(context.Background(), rc.Params{"jobid": job.ID})
		return err == nil && status["finished"] == true
	}, 5*time.Second, 20*time.Millisecond, "the job waited for a cp that was not stopped")
	require.Eventually(t, func() bool {
		_, err := os.Stat(filepath.Join(home, "cp-ended"))
		return err == nil
	}, 5*time.Second, 20*time.Millisecond, "cp went on after the job was stopped")
	assert.NoFileExists(t, filepath.Join(home, "slow-to", "big"))
}
