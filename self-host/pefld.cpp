// pef-ld as a tool on Mac OS 9 itself. The linker writes an application as a MacBinary file; here
// it becomes the application: its data, its resource fork and its Finder information.
#include "lld/Common/Driver.h"
#include "llvm/ADT/STLExtras.h"
#include "llvm/Support/Allocator.h"
#include "llvm/Support/CommandLine.h"
#include "llvm/Support/Error.h"
#include "llvm/Support/raw_ostream.h"
#include <fcntl.h>
#include <macfile.h>
#include <string>
#include <unistd.h>
#include <vector>
LLD_HAS_DRIVER(pef)

// Copy n bytes from one place to another, in the same file or in two. A piece at a time: a program
// can be larger than the memory that the link has left.
static bool copy(int from, off_t at, int to, off_t pos, size_t n) {
  std::vector<unsigned char> buf(256 << 10);
  while (n) {
    if (lseek(from, at, SEEK_SET) < 0) return false;
    ssize_t k = read(from, buf.data(), n < buf.size() ? n : buf.size());
    if (k <= 0 || lseek(to, pos, SEEK_SET) < 0) return false;
    for (ssize_t w = 0; w < k;) {
      ssize_t m = write(to, buf.data() + w, k - w);
      if (m <= 0) return false;
      w += m;
    }
    at += k; pos += k; n -= k;
  }
  return true;
}

static bool unpack(const std::string &path) {
  int fd = open(path.c_str(), O_RDWR);
  if (fd < 0) return false;
  unsigned char b[128];
  off_t size = lseek(fd, 0, SEEK_END);
  lseek(fd, 0, SEEK_SET);
  if (read(fd, b, 128) != 128 || b[0] || !b[1] || b[1] > 63 || b[74] || b[82]) { close(fd); return false; }
  auto u32 = [&](size_t i) { return size_t(b[i]) << 24 | b[i + 1] << 16 | b[i + 2] << 8 | b[i + 3]; };
  size_t data = u32(83), rsrc = u32(87), from = 128 + ((data + 127) & ~size_t(127));
  bool ok = off_t(from + rsrc) <= size;
  int res = ok ? open((path + "/..namedfork/rsrc").c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0666) : -1;
  ok = res >= 0 && copy(fd, from, res, 0, rsrc);
  if (res >= 0 && close(res)) ok = false;
  // The data fork moves down over the header.
  ok = ok && copy(fd, 128, fd, 0, data) && ftruncate(fd, data) == 0;
  if (close(fd)) ok = false;
  unsigned char info[16] = {};
  memcpy(info, &b[65], 8);
  return ok && mac_set_finder_info(path.c_str(), info) == 0;
}

int main(int argc, char **argv) {
  if (argc > 2 && llvm::StringRef(argv[1]) == "-flavor") { argv[2] = argv[0]; argv += 2; argc -= 2; }
  // rustc puts a long command line into a file (@file). Read it here: the output's name is in it.
  llvm::BumpPtrAllocator alloc;
  llvm::SmallVector<const char *, 0> full(argv, argv + argc);
  llvm::cl::ExpansionContext files(alloc, llvm::cl::TokenizeGNUCommandLine);
  if (llvm::Error e = files.expandResponseFiles(full)) {
    llvm::errs() << "pef-ld: error: " << llvm::toString(std::move(e)) << "\n";
    return 1;
  }
  std::vector<const char *> args(full.begin(), full.end());
  std::string host;
  if (llvm::is_contained(llvm::map_range(args, [](const char *x) { return llvm::StringRef(x); }), "--shared")) {
    // A macro crate is a plug-in of rustc: it uses rustc's C library, and has no start-up code.
    // The project's flags are those of a program.
    std::vector<const char *> keep;
    for (size_t i = 0; i < args.size(); i++) {
      llvm::StringRef x = args[i];
      bool more = i + 1 < args.size();
      if (more && (x == "--entry" || x == "--name" || x == "--size")) { i++; continue; }
      if (x.ends_with("/libmacos.a") || x.ends_with("/libc.a")) continue;
      if (more && x == "--imports" && host.empty()) {
        host = llvm::StringRef(args[i + 1]).rsplit('/').first.str() + "/plugin-host.json";
        keep.push_back("--imports"); keep.push_back(host.c_str());
      }
      keep.push_back(args[i]);
    }
    args = keep;
  }
  bool ok = lld::pef::link(args, llvm::outs(), llvm::errs(), false, false);
  std::string out;
  bool shared = false;
  for (size_t i = 1; i < full.size(); i++) {
    if (llvm::StringRef(full[i]) == "-o" && i + 1 < full.size()) out = full[i + 1];
    if (llvm::StringRef(full[i]) == "--shared") shared = true;
  }
  if (ok && !shared && !out.empty() && !unpack(out)) {
    llvm::errs() << "pef-ld: error: cannot make the application " << out << "\n";
    ok = false;
  }
  llvm::outs().flush(); llvm::errs().flush();
  return ok ? 0 : 1;
}
