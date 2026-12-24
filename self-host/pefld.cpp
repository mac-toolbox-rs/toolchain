// pef-ld as a tool on Mac OS 9 itself. The linker writes an application as a MacBinary file; here
// it becomes the application: its data, its resource fork and its Finder information.
#include "lld/Common/Driver.h"
#include "llvm/ADT/STLExtras.h"
#include "llvm/Support/raw_ostream.h"
#include <fcntl.h>
#include <macfile.h>
#include <string>
#include <unistd.h>
#include <vector>
LLD_HAS_DRIVER(pef)

static bool put(const std::string &path, const unsigned char *p, size_t n) {
  int fd = open(path.c_str(), O_WRONLY | O_TRUNC);
  if (fd < 0) return false;
  while (n) {
    ssize_t k = write(fd, p, n);
    if (k <= 0) { close(fd); return false; }
    p += k; n -= k;
  }
  return close(fd) == 0;
}

static bool unpack(const std::string &path) {
  std::vector<unsigned char> b;
  int fd = open(path.c_str(), O_RDONLY);
  if (fd < 0) return false;
  off_t size = lseek(fd, 0, SEEK_END);
  lseek(fd, 0, SEEK_SET);
  b.resize(size);
  size_t at = 0;
  for (ssize_t k; at < b.size() && (k = read(fd, b.data() + at, b.size() - at)) > 0;) at += k;
  close(fd);
  if (at != b.size() || at < 128 || b[0] || !b[1] || b[1] > 63 || b[74] || b[82]) return false;
  auto u32 = [&](size_t i) { return size_t(b[i]) << 24 | b[i + 1] << 16 | b[i + 2] << 8 | b[i + 3]; };
  size_t data = u32(83), rsrc = u32(87), from = 128 + ((data + 127) & ~size_t(127));
  if (from + rsrc > b.size()) return false;
  unsigned char info[16] = {};
  memcpy(info, &b[65], 8);
  return put(path, &b[128], data) && put(path + "/..namedfork/rsrc", &b[from], rsrc) &&
         mac_set_finder_info(path.c_str(), info) == 0;
}

int main(int argc, char **argv) {
  if (argc > 2 && llvm::StringRef(argv[1]) == "-flavor") { argv[2] = argv[0]; argv += 2; argc -= 2; }
  std::vector<const char *> args(argv, argv + argc);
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
  for (int i = 1; i < argc; i++) {
    if (llvm::StringRef(argv[i]) == "-o" && i + 1 < argc) out = argv[i + 1];
    if (llvm::StringRef(argv[i]) == "--shared") shared = true;
  }
  if (ok && !shared && !out.empty() && !unpack(out)) {
    llvm::errs() << "pef-ld: error: cannot make the application " << out << "\n";
    ok = false;
  }
  llvm::outs().flush(); llvm::errs().flush();
  return ok ? 0 : 1;
}
