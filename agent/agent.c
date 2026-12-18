/* The host agent: a system extension (an INIT, 68k code that also serves
 * PowerPC programs) through which a program on the Mac talks to a
 * computer on the Mac's serial port: its standard output and input, its
 * exit status, and where it was loaded (for a debugger on that computer).
 *
 * The extension is fat. Its INIT resource is 68k code: the loader, the
 * driver's header and a 68k copy of the agent, which is all that a 68k
 * Macintosh uses. Its PPCA resource is this same file compiled for
 * PowerPC, a code fragment: on a Power Macintosh the loader prepares it
 * (GetMemFragment) and the driver passes each call on to it, through a
 * routine descriptor. The later debugger half must be native code, since
 * it handles the processor's own exceptions.
 *
 * The agent keeps the code that every program would otherwise carry. A
 * program holds only the calls: it opens the driver ".RDbg" and makes
 * Control calls (below). When the driver is not there, or the host does
 * not answer, the program's console is what it was without the agent.
 *
 * The serial port is used directly, by polling the serial chip (the Zilog
 * 8530 that every Macintosh has, at the addresses in the low-memory
 * globals SCCRd and SCCWr), not through the Serial Driver: that works at
 * any interrupt level, which a debugger needs, and Mac OS 9's Serial
 * Driver for PowerPC does nothing in QEMU. While the agent is installed,
 * the modem port is the agent's.
 *
 * The line: 8 data bits, no parity, 1 stop bit, 57600 bit/s. A frame, in
 * either direction:
 *
 *   01 'R' type length(2 bytes, big-endian) payload sum
 *
 * where sum is the low byte of the sum of the type, the two length bytes
 * and the payload. From the Mac:
 *
 *   'H' version(1) code(1)              the agent was installed (at startup);
 *                                       code 1: 68k, 2: its PowerPC code
 *   'L' version(1) cpu(1) a(4) b(4) name   a program started: cpu 1 is 68k
 *                                       (a: the address of its image), 2
 *                                       PowerPC (a, b: the code address and
 *                                       the TOC of __crt_main). The host
 *                                       answers 'l', or first 'w' ("wait
 *                                       for me") and 'l' when it is ready.
 *                                       'l' with a first byte of 1 turns
 *                                       the debugger stub on (below).
 *   'O' bytes, 'E' bytes                standard output, standard error
 *   'I' max(2)                          the program reads standard input:
 *                                       the host answers 'i' with up to
 *                                       max bytes (none: the end)
 *   'X' status(4)                       the program ended
 *
 * The debugger stub (68k so far) serves gdb's remote protocol, without its
 * framing: the host takes a packet "$text#sum" from gdb, acknowledges it
 * and sends text in a 'g' frame; the stub answers with a 'G' frame, which
 * the host wraps for gdb. The stub takes the processor's exception vectors
 * for the errors, for trace and for TRAP #15 (gdb's breakpoint on 68k)
 * while a program is being debugged, and stops the program once at its
 * start. Stopped, it sends 'G' "Snn" (a signal number) and then answers
 * g and G (the registers d0-d7, a0-a7, sr, pc), m and M (memory), c, s, k
 * and D; anything else gets an empty answer, which tells gdb to do
 * without. A step over a Toolbox or system trap runs the trap whole: the
 * trap dispatcher drops the trace bit.
 */
#if defined(__m68k__)
#include <MacTypes.h>
#include <MacMemory.h>
#include <Resources.h>
#include <OSUtils.h>
#include <Gestalt.h>
#endif

enum { kVersion = 1, kHostWait = 60 /* ticks to wait for the host's first answer */ };

/* Control calls. csParam holds long words. */
enum {
  kAttach = 100,  /* cpu, a, b, name (a Pascal string): noErr when the host answered */
  kWrite = 101,   /* descriptor (1 or 2), address, length */
  kRead = 102,    /* address, length; gives back the count in the third long */
  kExit = 103     /* status */
};
enum { kNoHost = -28 /* notOpenErr */, kControlErr = -17 };

#define SCC_RD (*(volatile unsigned char **)0x1D8)
#define SCC_WR (*(volatile unsigned char **)0x1DC)
#define TICKS (*(volatile unsigned long *)0x16A)
enum { kCtl = 2, kData = 6 }; /* channel A, the modem port */

long agent_control(void *pb);
#if defined(__m68k__)
static void debug_hooks(int on);
static char debugging;
void stub_break(void);
#endif

static char attached;         /* the host answered the running program */

/* Sets the port up. It leaves the interrupt registers as they are: on a
   Macintosh Plus the mouse comes in through them. */
static void scc_init(void) {
  static const unsigned char regs[] = {
    4, 0x44,   /* x16 clock, 1 stop bit, no parity */
    3, 0xC1,   /* receive 8 bits, on */
    5, 0xEA,   /* DTR, send 8 bits, on, RTS */
    11, 0x50,  /* both clocks from the baud rate generator */
    12, 0x00, 13, 0x00,   /* 57600 bit/s from 3.6864 MHz */
    14, 0x01   /* the generator on */
  };
  unsigned i;
  (void)SCC_RD[kCtl];         /* the next write names a register */
  for (i = 0; i < sizeof regs; i++)
    SCC_WR[kCtl] = regs[i];
}

static void put(unsigned char c) {
  unsigned long give_up = TICKS + 60;
  while (!(SCC_RD[kCtl] & 0x04) && TICKS < give_up)
    ;
  SCC_WR[kData] = c;
}

/* Gives the next byte, or -1 after `wait` ticks without one (0: no limit). */
static int get(unsigned long wait) {
  unsigned long give_up = TICKS + wait;
  for (;;) {
    if (SCC_RD[kCtl] & 0x01)
      return SCC_RD[kData];
    if (wait && TICKS >= give_up)
      return -1;
  }
}

static void send(unsigned char type, const void *head, unsigned head_len,
                 const void *body, unsigned body_len) {
  const unsigned char *p;
  unsigned len = head_len + body_len, i;
  unsigned char sum = (unsigned char)(type + (len >> 8) + len);
  put(0x01); put('R'); put(type); put((unsigned char)(len >> 8)); put((unsigned char)len);
  for (p = head, i = 0; i < head_len; i++) { sum += p[i]; put(p[i]); }
  for (p = body, i = 0; i < body_len; i++) { sum += p[i]; put(p[i]); }
  put(sum);
}

/* Receives a frame: its type, or -1 (no frame in time, or a damaged one).
   Up to max bytes of the payload go to buf, and *len is their number. */
static int receive(void *buf, unsigned max, unsigned *len, unsigned long wait) {
  unsigned char *out = buf, sum;
  unsigned n, i;
  int c, type, hi, lo;
  for (;;) {
    c = get(wait);
    if (c < 0) return -1;
    if (c != 0x01) continue;
    c = get(wait ? wait : 60);
    if (c == 'R') break;
  }
  if ((type = get(60)) < 0 || (hi = get(60)) < 0 || (lo = get(60)) < 0) return -1;
  n = ((unsigned)hi << 8) | (unsigned)lo;
  sum = (unsigned char)(type + hi + lo);
  *len = n < max ? n : max;
  for (i = 0; i < n; i++) {
    if ((c = get(60)) < 0) return -1;
    sum += (unsigned char)c;
    if (i < max) out[i] = (unsigned char)c;
  }
  if ((c = get(60)) < 0 || (unsigned char)c != sum) return -1;
  return type;
}

static void put_long(unsigned char *p, unsigned long v) {
  p[0] = (unsigned char)(v >> 24); p[1] = (unsigned char)(v >> 16);
  p[2] = (unsigned char)(v >> 8); p[3] = (unsigned char)v;
}

long agent_control(void *pb) {
  short code = *(short *)((char *)pb + 26);
  long *arg = (long *)((char *)pb + 28);
  unsigned char head[10], reply[4];
  unsigned n;
  int type;
  switch (code) {
  case kAttach: {
    const unsigned char *name = (const unsigned char *)arg[3];
    unsigned long wait = kHostWait;
    attached = 0;
    scc_init();
    while (SCC_RD[kCtl] & 0x01)     /* what is left of an earlier program */
      (void)SCC_RD[kData];
    head[0] = kVersion; head[1] = (unsigned char)arg[0];
    put_long(head + 2, (unsigned long)arg[1]);
    put_long(head + 6, (unsigned long)arg[2]);
    send('L', head, 10, name + 1, name[0]);
    for (;;) {
      type = receive(reply, sizeof reply, &n, wait);
      if (type == 'w') { wait = 0; continue; }
      if (type == 'l') {
        attached = 1;
#if defined(__m68k__)
        if (n >= 1 && reply[0] == 1) {
          debug_hooks(1);
          stub_break();                     /* the program stops here, before its main */
        }
#endif
        return 0;
      }
      if (type < 0 && wait) return kNoHost;
    }
  }
  case kWrite: {
    const char *p = (const char *)arg[1];
    unsigned long left = (unsigned long)arg[2];
    if (!attached) return kNoHost;
    while (left) {
      unsigned k = left > 1024 ? 1024 : (unsigned)left;
      send(arg[0] == 2 ? 'E' : 'O', 0, 0, p, k);
      p += k; left -= k;
    }
    return 0;
  }
  case kRead: {
    unsigned long max = (unsigned long)arg[1];
    if (!attached) return kNoHost;
    if (max > 1024) max = 1024;
    head[0] = (unsigned char)(max >> 8); head[1] = (unsigned char)max;
    send('I', head, 2, 0, 0);
    do
      type = receive((void *)arg[0], (unsigned)max, &n, 0);
    while (type != 'i');
    arg[2] = (long)n;
    return 0;
  }
  case kExit:
    if (!attached) return kNoHost;
    put_long(head, (unsigned long)arg[0]);
    send('X', head, 4, 0, 0);
    attached = 0;
#if defined(__m68k__)
    if (debugging) debug_hooks(0);
#endif
    return 0;
  }
  return kControlErr;
}

#if defined(__m68k__)
extern char agent_driver[];
extern char __start[];
short get_mem_fragment(void *addr, long length, const unsigned char *name, long flags,
                       long *connection, void **main_addr, unsigned char *error_name);
long (*agent_native)(void *pb);   /* the PowerPC agent_control, or 0 (driver.S calls it) */

static char installed;        /* this copy is the one in the system heap */

/* A routine descriptor for the PowerPC agent_control: called as a 68k C
   function, it has the Mixed Mode Manager call the PowerPC one. */
static struct {
  unsigned short trap;        /* _MixedModeMagic */
  unsigned char version, flags;
  unsigned long reserved1;
  unsigned char reserved2, selector_info;
  unsigned short count;       /* routines, less one */
  unsigned long proc_info;
  unsigned char reserved3, isa;
  unsigned short routine_flags;
  void *proc;                 /* the function's transition vector */
  unsigned long reserved4, selector;
} native_call = {
  0xAAFE, 7, 0, 0, 0, 0, 0,
  0xF1,                       /* C, on the stack: a long result, one long parameter */
  0, 1 /* PowerPC */, 0x0004 /* run it as native code */, 0, 0, 0
};

/* On a Power Macintosh: prepares the PowerPC copy of the agent. */
static void load_native(void) {
  static const unsigned char name[] = "\pRust Host Agent";
  unsigned char error_name[256];
  void **saved_zone = *(void ***)0x118;    /* TheZone */
  void *entry = 0;
  long connection, size;
  Handle h;
  Ptr copy;
  /* The Code Fragment Manager's trap is past the trap table of a Macintosh
     Plus or SE (ROM85), where asking for it would mean another trap. */
  if (*(short *)0x28E & 0x4000) return;
  if (GetToolTrapAddress(0xAA5A) == GetToolTrapAddress(0xA89F)) return;
  /* A 68k Mac can have a Code Fragment Manager too (CFM-68K). */
  if (Gestalt('sysa', &size) != noErr || size != 2 /* PowerPC */) return;
  h = Get1Resource('PPCA', 128);
  if (!h) return;
  size = GetHandleSize(h);
  copy = NewPtrSys(size);
  if (!copy) return;
  BlockMove(*h, copy, size);
  ReleaseResource(h);
  *(void **)0x118 = *(void **)0x2A6;       /* its data goes to the system heap too */
  if (get_mem_fragment(copy, size, name, 5 /* a copy of its own */, &connection, &entry,
                       error_name) == 0 && entry) {
    native_call.proc = entry;
    agent_native = (long (*)(void *))&native_call;
  } else {
    DisposePtr(copy);                      /* a 68k Mac with CFM-68K, most likely */
  }
  *(void ***)0x118 = saved_zone;
}

/* ---- The debugger stub ---- */

/* The compiler may call this for a copy; there is no C library here. */
void *memcpy(void *dst, const void *src, unsigned long n) {
  char *d = dst;
  const char *p = src;
  while (n--) *d++ = *p++;
  return dst;
}

/* What driver.S saved on the stack before it called stub_enter. */
struct saved {
  unsigned long d[8], a[7];
  unsigned short vector;
  unsigned short frame[1];    /* the processor's exception frame */
};

extern void *exc_vectors[9];  /* driver.S: the handlers, in the order of vector_of */
static const unsigned char vector_of[9] = {2, 3, 4, 5, 6, 7, 8, 9, 47};
static void *old_vectors[9];
static unsigned char step_level;              /* the interrupt level a step started at */
static unsigned short *step_at, step_word;   /* the breakpoint of a step over a trap */
void *stub_recover_sp;        /* driver.S: where a bus error inside stub_copy goes back to */
long stub_copy(void *dst, const void *src, long n);   /* -1: the memory is not there */
/* stub_break (above) is a TRAP #15. */
void stub_exit(void);         /* _ExitToShell */
void stub_enter(struct saved *s);

static void debug_hooks(int on) {
  int i;
  for (i = 0; i < 9; i++) {
    void *volatile *v = (void *volatile *)(unsigned long)(vector_of[i] * 4);
    if (on) { old_vectors[i] = *v; *v = exc_vectors[i]; }
    else *v = old_vectors[i];
  }
  debugging = (char)on;
}

static const char digits[] = "0123456789abcdef";

static char *hex_out(char *out, const unsigned char *p, unsigned n) {
  while (n--) { *out++ = digits[*p >> 4]; *out++ = digits[*p++ & 15]; }
  return out;
}

static int hex_digit(int c) {
  if (c >= '0' && c <= '9') return c - '0';
  c |= 0x20;
  return c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
}

static const char *hex_number(const char *p, unsigned long *v) {
  int d;
  *v = 0;
  while ((d = hex_digit(*p)) >= 0) { *v = (*v << 4) | (unsigned)d; p++; }
  return p;
}

static void hex_in(unsigned char *out, const char *p, unsigned n) {
  while (n--) { *out++ = (unsigned char)((hex_digit(p[0]) << 4) | hex_digit(p[1])); p += 2; }
}

/* The program stopped: talk to the debugger until it says to go on. */
void stub_enter(struct saved *s) {
  static char buf[560];
  static unsigned char tmp[264];
  static const unsigned char sizes[16] = {8, 8, 12, 12, 16, 8, 8, 60, 8, 20, 32, 92, 8, 8, 8, 8};
  unsigned short *srp = s->frame, trap15 = 0x4E4F, word;
  unsigned long *pcp, sp, regs[18], addr, len;
  unsigned size, n, i;
  const char *p;
  int type, sig;

  if (*(unsigned char *)0x12F == 0) {       /* CPUFlag: a 68000's frames have no format word */
    size = 6;
    if (s->vector == 2 || s->vector == 3) { srp += 4; size = 14; }
  } else {
    size = sizes[s->frame[3] >> 12];
  }
  pcp = (unsigned long *)(srp + 1);
  sp = (unsigned long)s->frame + size;
  *srp &= 0x7FFF;                           /* trace off */
  /* A step that an interrupt got in front of: this trace is in the
     interrupt's handler (QEMU's 68040 traces there). Let it run: when it
     returns to the program, the program's own sr has the trace bit still. */
  if (s->vector == 9 && ((*srp >> 8) & 7) > step_level) return;
  if (step_at) {
    stub_copy(step_at, &step_word, 2);
    step_at = 0;
  }
  /* gdb wants a breakpoint's own address, not the one after the trap. */
  if (s->vector == 47) *pcp -= 2;
  sig = s->vector == 9 || s->vector == 47 ? 5 : s->vector == 4 || s->vector == 8 ? 4 :
        s->vector == 5 ? 8 : s->vector == 2 || s->vector == 3 ? 10 : 6;
  buf[0] = 'S'; buf[1] = digits[sig >> 4]; buf[2] = digits[sig & 15];
  send('G', buf, 3, 0, 0);
  for (;;) {
    type = receive(buf, sizeof buf - 1, &n, 0);
    if (type != 'g') continue;
    buf[n] = 0;
    n = 0;                                  /* the answer's length */
    switch (buf[0]) {
    case 'g':
      for (i = 0; i < 8; i++) regs[i] = s->d[i];
      for (i = 0; i < 7; i++) regs[8 + i] = s->a[i];
      regs[15] = sp; regs[16] = *srp; regs[17] = *pcp;
      n = (unsigned)(hex_out(buf, (unsigned char *)regs, sizeof regs) - buf);
      break;
    case 'G':
      hex_in((unsigned char *)regs, buf + 1, sizeof regs);
      for (i = 0; i < 8; i++) s->d[i] = regs[i];
      for (i = 0; i < 7; i++) s->a[i] = regs[8 + i];
      *srp = (unsigned short)regs[16]; *pcp = regs[17];   /* the stack pointer stays */
      buf[0] = 'O'; buf[1] = 'K'; n = 2;
      break;
    case 'm':
      p = hex_number(buf + 1, &addr);
      hex_number(p + 1, &len);
      if (len > 256) len = 256;
      if (stub_copy(tmp, (void *)addr, (long)len) == 0)
        n = (unsigned)(hex_out(buf, tmp, (unsigned)len) - buf);
      else { buf[0] = 'E'; buf[1] = '0'; buf[2] = '1'; n = 3; }
      break;
    case 'M':
      p = hex_number(buf + 1, &addr);
      p = hex_number(p + 1, &len);
      if (len > 256) len = 256;
      hex_in(tmp, p + 1, (unsigned)len);
      if (stub_copy((void *)addr, tmp, (long)len) == 0) { buf[0] = 'O'; buf[1] = 'K'; n = 2; }
      else { buf[0] = 'E'; buf[1] = '0'; buf[2] = '1'; n = 3; }
      break;
    case 's':
    case 'c':
      /* A trap that is still there is not gdb's (it takes its own out
         before it goes on): the stop at the program's start. Go past it. */
      if (stub_copy(&word, (void *)*pcp, 2) == 0 && word == trap15) *pcp += 2;
      if (buf[0] == 'c') return;
      /* The trap dispatcher forgets the trace bit, so a step at a trap
         word is a breakpoint after it. In ROM that cannot be written. */
      if (stub_copy(&word, (void *)*pcp, 2) == 0 && (word & 0xF000) == 0xA000) {
        step_at = (unsigned short *)(*pcp + 2);
        if (stub_copy(&step_word, step_at, 2) == 0 && stub_copy(step_at, &trap15, 2) == 0 &&
            stub_copy(&word, step_at, 2) == 0 && word == trap15)
          return;
        step_at = 0;
      }
      *srp |= 0x8000;
      step_level = (unsigned char)((*srp >> 8) & 7);
      return;
    case 'k':
      debug_hooks(0);
      attached = 0;
      *pcp = (unsigned long)stub_exit;
      return;
    case 'D':
      buf[0] = 'O'; buf[1] = 'K';
      send('G', buf, 2, 0, 0);
      debug_hooks(0);
      return;
    }
    send('G', buf, n, 0, 0);
  }
}

/* _DrvrInstall: makes the device control entry for a unit number. */
static short drvr_install(void *drvr, short ref) {
  register void *a0 __asm__("a0") = drvr;
  register long d0 __asm__("d0") = ref;
  __asm__ __volatile__(".short 0xA03D" : "+r"(d0), "+r"(a0) : : "d1", "d2", "a1", "cc", "memory");
  return (short)d0;
}

/* Puts the driver in a free place of the unit table. */
static int install_driver(void) {
  Handle *table = *(Handle **)0x11C;       /* UTableBase */
  short count = *(short *)0x1D2;           /* UnitNtryCnt */
  short unit;
  char *dce;
  for (unit = count - 1; unit >= 12 && table[unit]; unit--)
    ;
  if (unit < 12) return 0;
  if (drvr_install(agent_driver, (short)~unit) != 0) return 0;
  table = *(Handle **)0x11C;
  if (!table[unit]) return 0;
  dce = *table[unit];
  *(char **)dce = agent_driver;            /* dCtlDriver: a pointer (not dRAMBased) */
  *(short *)(dce + 4) = *(short *)agent_driver;   /* dCtlFlags */
  return 1;
}

/* The system calls this once at startup, in the resource. It copies the
   image to a block in the system heap that stays, and calls the copy
   (whose start code relocates it), which installs the driver. */
int main(void) {
  if (!installed) {
    Handle h = Get1Resource('INIT', 128);
    Size size;
    Ptr copy;
    if (!h) return 0;
    size = GetHandleSize(h);
    copy = NewPtrSys(size);
    if (!copy) return 0;
    installed = 1;
    BlockMove(__start, copy, size);
    installed = 0;
    ((void (*)(void))copy)();
    return 0;
  }
  scc_init();
  load_native();
  if (install_driver()) {
    unsigned char hello[2];
    hello[0] = kVersion; hello[1] = agent_native ? 2 : 1;
    send('H', hello, 2, 0, 0);
  }
  return 0;
}
#endif
