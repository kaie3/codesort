//! Linux file access for the default-write CLI.
use rustix::fs::{flistxattr_query, open, openat, Mode, OFlags};
use std::{
    ffi::OsStr,
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

pub const MAX_SOURCE_BYTES: u64 = 4 * 1024 * 1024;

fn blocked(reason: &str) -> io::Error {
    io::Error::other(reason)
}

fn directory_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn dir_beneath(mut dir: File, rel: &Path) -> io::Result<File> {
    for component in rel.components() {
        let Component::Normal(name) = component else {
            return Err(blocked("invalid path component in source directory"));
        };
        dir = openat(&dir, name, directory_flags(), Mode::empty())?.into();
    }
    Ok(dir)
}

fn abs_dir(path: &Path) -> io::Result<File> {
    let rel = path
        .strip_prefix("/")
        .map_err(|_| blocked("expected an absolute path"))?;
    let root: File = open("/", directory_flags(), Mode::empty())?.into();
    dir_beneath(root, rel)
}

fn open_regular(dir: &File, name: &OsStr) -> io::Result<(File, Metadata)> {
    let fd: File = openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )?
    .into();
    let m = fd.metadata()?;
    if !m.is_file() {
        return Err(blocked("not a regular file"));
    }
    Ok((fd, m))
}

pub fn read_small(path: &Path, limit: u64) -> io::Result<String> {
    let dir = abs_dir(path.parent().ok_or_else(|| blocked("missing parent"))?)?;
    let (f, _) = open_regular(
        &dir,
        path.file_name().ok_or_else(|| blocked("missing name"))?,
    )?;
    let bytes = read_bounded(&f, limit)?;
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn read_prefix(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let dir = abs_dir(path.parent().ok_or_else(|| blocked("missing parent"))?)?;
    let (f, _) = open_regular(
        &dir,
        path.file_name().ok_or_else(|| blocked("missing name"))?,
    )?;
    let mut bytes = Vec::new();
    f.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn reject_extended_metadata(f: &File) -> io::Result<()> {
    match flistxattr_query(f) {
        Ok(0) | Err(rustix::io::Errno::OPNOTSUPP) => Ok(()),
        Ok(_) => Err(blocked(
            "source has extended attributes; refusing to discard them",
        )),
        Err(err) => Err(err.into()),
    }
}

fn read_bounded(f: &File, limit: u64) -> io::Result<Vec<u8>> {
    let mut result = Vec::new();
    f.take(limit + 1).read_to_end(&mut result)?;
    if result.len() as u64 > limit {
        return Err(blocked("file exceeds the read size limit"));
    }
    Ok(result)
}

pub struct Root {
    dir: File,
    path: PathBuf,
}

pub struct Source {
    dir: File,
    path: PathBuf,
    file: File,
    metadata: Metadata,
}

impl Root {
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            dir: abs_dir(path)?,
            path: path.to_path_buf(),
        })
    }

    pub fn source(&self, path: &Path) -> io::Result<Source> {
        let relative = path
            .strip_prefix(&self.path)
            .map_err(|_| blocked("source is outside the project"))?;
        let name = relative
            .file_name()
            .ok_or_else(|| blocked("missing source file name"))?;
        let parent = relative
            .parent()
            .ok_or_else(|| blocked("missing source parent"))?;
        let dir = dir_beneath(self.dir.try_clone()?, parent)?;
        let (file, metadata) = open_regular(&dir, name)?;
        if metadata.nlink() != 1 {
            return Err(blocked("hard-linked source; refusing to process it"));
        }
        Ok(Source {
            dir,
            path: path.to_path_buf(),
            file,
            metadata,
        })
    }
}

impl Source {
    pub fn read(&self) -> io::Result<String> {
        let bytes = read_bounded(&self.file, MAX_SOURCE_BYTES)?;
        String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub fn replace(&self, old: &[u8], new: &[u8]) -> io::Result<()> {
        if new.len() as u64 > MAX_SOURCE_BYTES {
            return Err(blocked("output exceeds the source size limit"));
        }
        if self.metadata.mode() & 0o222 == 0 {
            return Err(blocked("read-only source; refusing replacement"));
        }
        if self.metadata.mode() & 0o7000 != 0 {
            return Err(blocked(
                "source carries special permission bits; refusing replacement",
            ));
        }
        reject_extended_metadata(&self.file)?;
        // Pin the directory with a file descriptor instead of reopening it by
        // an absolute path when creating/renaming the temporary file.
        let dir_link = PathBuf::from(format!("/proc/self/fd/{}", self.dir.as_raw_fd()));
        let mut temp = NamedTempFile::new_in(&dir_link)?;
        let tm = temp.as_file().metadata()?;
        if tm.uid() != self.metadata.uid() || tm.gid() != self.metadata.gid() {
            return Err(blocked("replacement would change file ownership"));
        }
        temp.write_all(new)?;
        temp.as_file()
            .set_permissions(self.metadata.permissions())?;
        temp.as_file().sync_all()?;
        let name = self
            .path
            .file_name()
            .ok_or_else(|| blocked("missing file name"))?;
        let (now, m) = open_regular(&self.dir, name)?;
        let previously = &self.metadata;
        let left = (m.dev(), m.ino(), m.ctime(), m.ctime_nsec());
        let right = (
            previously.dev(),
            previously.ino(),
            previously.ctime(),
            previously.ctime_nsec(),
        );
        if left != right
            || m.nlink() != 1
            || read_bounded(&now, MAX_SOURCE_BYTES)? != old
            || fs::read_link(&dir_link)?
                != self
                    .path
                    .parent()
                    .ok_or_else(|| blocked("missing parent"))?
        {
            return Err(blocked(
                "source or parent changed during sorting; refusing replacement",
            ));
        }
        temp.persist(dir_link.join(name)).map_err(|e| e.error)?;
        self.dir.sync_all()?;
        Ok(())
    }
}
