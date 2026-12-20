; The agent's device driver, ".RDbg": how a program reaches the agent.
;
; A program opens the driver by name (OpenDriver; an error means that the
; agent is not installed) and makes Control calls on it; src/control.rs has
; the calls. The Device Manager calls a driver's routines with the parameter
; block in a0 and the device control entry in a1. A routine that was not
; called "immediately" ends through jIODone.
;
; Everything here is reached PC-relative, as the Rust code reaches it
; (build.sh): the image has no absolute pointer for the start code to
; relocate.
	.text
	.globl	agent_driver
	.p2align 1
agent_driver:
	.short	0x4F00                       ; dNeedLock, and it answers read, write, control, status
	.short	0, 0, 0                      ; no periodic action, no events, no menu
	.short	drv_ok - agent_driver        ; open
	.short	drv_bad - agent_driver       ; prime
	.short	drv_control - agent_driver   ; control
	.short	drv_bad - agent_driver       ; status
	.short	drv_ok - agent_driver        ; close
	.byte	5
	.ascii	".RDbg"
	.p2align 1

drv_ok:
	moveq	#0, %d0
	rts

drv_bad:
	moveq	#-17, %d0                    ; controlErr
	bra	done

drv_control:
	move.w	(26, %a0), %d1               ; csCode: killIO returns at once
	sub.w	#1, %d1
	bne	1f
	moveq	#0, %d0
	rts
1:	movem.l	%a0-%a1, -(%sp)
	move.l	%a0, -(%sp)
	move.l	(agent_native, %pc), %d1     ; the PowerPC code, when it was loaded
	beq	3f
	move.l	%d1, %a1
	jsr	(%a1)
	bra	4f
3:	jsr	(agent_control, %pc)         ; agent_control(pb) (src/control.rs)
4:
	lea	(4, %sp), %sp
	movem.l	(%sp)+, %a0-%a1
done:	move.w	(6, %a0), %d1                ; ioTrap
	btst	#9, %d1                      ; an immediate call returns to its caller
	bne	2f
	move.l	0x8FC, -(%sp)                ; jIODone, with the result in d0 and the entry in a1
2:	rts

; short get_mem_fragment(addr, length, name, flags, connection, main, error_name):
; the Code Fragment Manager's GetMemFragment, a Pascal function behind a
; dispatch trap, for a C caller. The C convention (rustc's and clang's)
; returns a short sign-extended to a long in d0: the caller may use all of
; d0.
	.globl	get_mem_fragment
get_mem_fragment:
	lea	(4, %sp), %a0
	move.w	#0, -(%sp)                   ; the result
	move.l	(0, %a0), -(%sp)
	move.l	(4, %a0), -(%sp)
	move.l	(8, %a0), -(%sp)
	move.l	(12, %a0), -(%sp)
	move.l	(16, %a0), -(%sp)
	move.l	(20, %a0), -(%sp)
	move.l	(24, %a0), -(%sp)
	move.w	#3, -(%sp)                   ; the selector of GetMemFragment
	.short	0xAA5A                       ; _CodeFragmentDispatch
	move.w	(%sp)+, %d0
	ext.l	%d0
	rts

; ---- The debugger stub's exception handlers (src/stub.rs: stub_enter) ----
;
; Each pushes its vector number and goes on to exc_common, which masks the
; interrupts, saves d0-d7 and a0-a6 under the exception frame and calls
; stub_enter with their address. stub_enter may change them and the frame's
; sr and pc; when it returns, the program goes on.
exc_2:
	move.l	%d0, -(%sp)
	move.l	(stub_recover_sp, %pc), %d0  ; a fault of the stub's own memory access
	bne	stub_fault
	move.l	(%sp)+, %d0
	move.w	#2, -(%sp)
	bra	exc_common
exc_3:
	move.l	%d0, -(%sp)
	move.l	(stub_recover_sp, %pc), %d0  ; a fault of the stub's own memory access
	bne	stub_fault
	move.l	(%sp)+, %d0
	move.w	#3, -(%sp)
	bra	exc_common
exc_4:
	move.w	#4, -(%sp)
	bra	exc_common
exc_5:
	move.w	#5, -(%sp)
	bra	exc_common
exc_6:
	move.w	#6, -(%sp)
	bra	exc_common
exc_7:
	move.w	#7, -(%sp)
	bra	exc_common
exc_8:
	move.w	#8, -(%sp)
	bra	exc_common
exc_9:
	move.w	#9, -(%sp)
	bra	exc_common
exc_47:
	move.w	#47, -(%sp)
	bra	exc_common
exc_common:
	.short	0x007C, 0x0700               ; ori #0x0700, sr
	movem.l	%d0-%d7/%a0-%a6, -(%sp)
	move.l	%sp, -(%sp)
	jsr	(stub_enter, %pc)
	lea	(4, %sp), %sp
	movem.l	(%sp)+, %d0-%d7/%a0-%a6
	lea	(2, %sp), %sp
	.short	0x4E73                       ; rte

; long stub_copy(void *dst, const void *src, long n): copies bytes; when the
; memory is not there (a bus error), gives -1.
	.globl	stub_copy
stub_copy:
	lea	(stub_recover_sp, %pc), %a0
	move.l	%sp, (%a0)
	move.l	(4, %sp), %a1
	move.l	(8, %sp), %a0
	move.l	(12, %sp), %d1
	bra	2f
1:	move.b	(%a0)+, (%a1)+
2:	sub.l	#1, %d1
	bpl	1b
	moveq	#0, %d0
3:	lea	(stub_recover_sp, %pc), %a0
	clr.l	(%a0)
	rts
stub_fault:
	move.l	(stub_recover_sp, %pc), %sp  ; drop the exception frame
	moveq	#-1, %d0
	bra	3b

	.globl	stub_break
stub_break:
	.short	0x4E4F                       ; trap #15
	rts

	.globl	stub_exit
stub_exit:
	.short	0xA9F4                       ; _ExitToShell

; The handlers, in the order of stub.rs's VECTORS, as offsets from exc_2
; (the code reaches everything PC-relative, so the image has no absolute
; pointer for the start code to relocate).
	.globl	exc_2, exc_offsets
	.p2align 1
exc_offsets:
	.short	0, exc_3 - exc_2, exc_4 - exc_2, exc_5 - exc_2, exc_6 - exc_2
	.short	exc_7 - exc_2, exc_8 - exc_2, exc_9 - exc_2, exc_47 - exc_2

	.data
	.p2align 1
; The PowerPC agent_control's routine descriptor, or 0 (src/loader.rs sets it).
	.globl	agent_native
agent_native:
	.long	0
; Where a bus error inside stub_copy goes back to (0: not in stub_copy).
stub_recover_sp:
	.long	0
