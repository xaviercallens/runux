import KcoreProofs
import KcoreProofs.Common
open Aeneas Aeneas.Std Result ControlFlow kcore.proof

/-!
# N2 proofs for `kcore::udp` beyond `checksum`

Theorems about the Aeneas translation (`Kcore.lean`) of `arp_reply`, `parse`,
`build` and their helpers in `crates/kcore/src/udp.rs`. `checksum` is proved
in `KcoreProofs.lean`. `f x ⦃ r => P r ⦄` means: the translated `f x` does
not panic (no overflow, no out-of-bounds index or slice) and its result
satisfies `P`.
-/

namespace kcore.udp.proof

attribute [step] checksum_spec

@[step]
theorem headers_spec : udp.HEADERS ⦃ h => h.val = 42 ⦄ := by
  unfold udp.HEADERS
  step*

/-- `build` never panics. It refuses a payload longer than 1472 bytes;
otherwise it returns the frame length `42 + payload.len` and the payload is
the end of the frame. -/
theorem build_spec (out : Array U8 1514#usize) (mac : Array U8 6#usize) (ip : Array U8 4#usize)
    (port : U16) (dst : udp.Peer) (payload : Slice U8) :
    udp.build out mac ip port dst payload ⦃ r =>
      (r.1 = none ↔ 1472 < payload.length) ∧
      ∀ n, r.1 = some n → n.val = 42 + payload.length ∧
        ∀ k < payload.length, r.2.val[42 + k]! = payload.val[k]! ⦄ := by
  unfold udp.build
  simp only [udp.MAX_PAYLOAD]
  step*
  all_goals simp_all
  intro k hk
  rw [List.setSlice!_getElem?_middle _ _ _ _ ⟨by omega, by simpa using hk, by simp; omega⟩]
  simp [List.getElem?_eq_getElem hk]

@[step]
theorem be16_spec (bytes : Slice U8) (at' : Usize) (h : at'.val + 1 < bytes.length) :
    udp.be16 bytes at' ⦃ v => v.val = bytes.val[at'.val]!.val * 256 + bytes.val[at'.val + 1]!.val ⦄ := by
  unfold udp.be16
  step*
  have h0 : i.val < 256 := by have := i.hBounds; simpa using this
  have h4 : i4.val < 256 := by have := i4.hBounds; simpa using this
  have hi1 : i1.val = i.val := by rw [i1_post, UScalar.cast_val_eq]; simp; omega
  have hi5 : i5.val = i4.val := by rw [i5_post, UScalar.cast_val_eq]; simp; omega
  have hi2 : i2.val = i.val <<< 8 := by
    rw [i2_post, hi1]; apply Nat.mod_eq_of_lt
    rw [Nat.shiftLeft_eq]; simp [U16.size, U16.numBits]; omega
  have hi : i = bytes.val[at'.val]! := by rw [i_post, getElem!_of_lt]
  have hi4 : i4 = bytes.val[at'.val + 1]! := by
    have h' : at'.val + 1 < bytes.val.length := h
    rw [i4_post, getElem!_of_lt _ _ h']
    congr 1
  rw [UScalar.val_or, hi2, hi5, ← Nat.shiftLeft_add_eq_or_of_lt (by simpa using h4),
    Nat.shiftLeft_eq, hi, hi4]

/-- `bytes_equal` never panics and says whether `want` is at `at` in `frame`. -/
@[step]
theorem bytes_equal_spec (frame : Slice U8) (at' : Usize) (want : Slice U8) :
    udp.bytes_equal frame at' want ⦃ b =>
      b = true ↔ (at'.val + want.length ≤ frame.length ∧
        ∀ k < want.length, frame.val[at'.val + k]! = want.val[k]!) ⦄ := by
  unfold udp.bytes_equal
  dsimp only
  split
  · simp only [WP.spec_ok, Bool.false_eq_true, false_iff, not_and]
    intro h
    scalar_tac
  · step
    split
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff, not_and]
      intro h
      scalar_tac
    · have hfit : at'.val + want.length ≤ frame.length := by scalar_tac
      unfold udp.bytes_equal_loop
      apply loop.spec_decr_nat (fun k => want.length - k.val)
        (fun k => k.val ≤ want.length ∧ ∀ j < k.val, frame.val[at'.val + j]! = want.val[j]!)
      · rintro k ⟨hk, heq⟩
        unfold udp.bytes_equal_loop.body
        have hkl : k < want.len → k.val < want.length := fun h => by scalar_tac
        step*
        · have hkv := hkl ‹_›
          have hne : i2 ≠ i3 := by
            have : (i2 != i3) = true := ‹_›
            simpa only [bne_iff_ne, ne_eq] using this
          simp only [Bool.false_eq_true, false_iff, not_and]
          intro _ hall
          apply hne
          rw [i2_post, i3_post, ← getElem!_of_lt, ← getElem!_of_lt, i1_post]
          exact hall k.val hkv
        · have hkv := hkl ‹_›
          have heq' : i2 = i3 := by
            have : ¬(i2 != i3) = true := ‹_›
            simp only [bne_iff_ne, ne_eq, Decidable.not_not] at this
            exact this
          refine ⟨by omega, ?_, by omega⟩
          intro j hj
          rcases Nat.lt_or_eq_of_le (Nat.le_of_lt_succ (k1_post ▸ hj)) with hj | rfl
          · exact heq j hj
          · rw [getElem!_of_lt _ _ (by scalar_tac), getElem!_of_lt _ _ (by scalar_tac)]
            have h2 := i2_post
            have h3 := i3_post
            simp only [i1_post] at h2
            rw [← h2, ← h3, heq']
      · exact ⟨by simp, fun j hj => by simp at hj⟩

/-- **`parse`.** For every frame, the translated `kcore::udp::parse` does not
panic. When it returns a datagram: the frame is IPv4 (`0x0800`, header
length 5) carrying UDP (protocol 17), addressed to `ip` and `port`, the IPv4
header's one's-complement sum is `0` modulo `0xFFFF` (RFC 1071 check), and
the payload is the bytes of the frame from offset 42 on. -/
theorem parse_spec (frame : Slice U8) (ip : Array U8 4#usize) (port : U16) :
    udp.parse frame ip port ⦃ r => ∀ peer payload, r = some (peer, payload) →
      42 + payload.length ≤ frame.length ∧
      frame.val[12]!.val = 8 ∧ frame.val[13]!.val = 0 ∧ frame.val[14]!.val = 0x45 ∧
      frame.val[23]!.val = 17 ∧
      (∀ k < 4, frame.val[30 + k]! = ip.val[k]!) ∧
      frame.val[36]!.val * 256 + frame.val[37]!.val = port.val ∧
      wordSum ((frame.val.slice 14 34).map (fun x => x.val)) % 65535 = 0 ∧
      payload.val = (frame.val.drop 42).take payload.length ⦄ := by
  unfold udp.parse
  simp only [udp.HEADERS]
  step*
  intro peer pl h
  simp only [Option.some.injEq, Prod.mk.injEq] at h
  obtain ⟨-, rfl⟩ := h
  have hfl : 42 ≤ frame.val.length := by
    have : ¬ frame.len < i1 := ‹_›
    have : ¬ frame.len.val < i1.val := this
    rw [Slice.len_val] at this
    simp only [Slice.length] at this
    omega
  have hh : ∀ k < 20, header.val[k]! = frame.val[14 + k]! := by
    intro k hk
    rw [header_post, List.getElem!_slice _ _ _ _ ⟨by omega, by omega⟩]
  have hend : «end».val ≤ frame.val.length := by
    have : ¬ «end» > frame.len := ‹_›
    have : ¬ frame.len.val < «end».val := this
    rw [Slice.len_val] at this
    simp only [Slice.length] at this
    omega
  have hend34 : 34 ≤ «end».val := by
    have : ¬ «end» < 34#usize := ‹_›
    scalar_tac
  have hdl : datagram.val.length = «end».val - 34 := datagram_post1
  have hlen : len.val ≤ datagram.val.length := by
    have : ¬ len > datagram.len := ‹_›
    have : ¬ datagram.len.val < len.val := this
    rw [Slice.len_val] at this
    simp only [Slice.length] at this
    omega
  have hlen8 : 8 ≤ len.val := by
    have : ¬ len < 8#usize := ‹_›
    scalar_tac
  have hd : ∀ k, k < «end».val - 34 → datagram.val[k]! = frame.val[34 + k]! := by
    intro k hk
    rw [datagram_post, List.getElem!_slice _ _ _ _ ⟨by omega, by omega⟩]
  have byte_eq : ∀ (x y : U8), ¬ (x != y) = true → x = y := by
    intro x y hxy
    simpa only [bne_iff_ne, ne_eq, Decidable.not_not] using hxy
  have hfr : ∀ k (hk : k < frame.val.length), frame.val[k] = frame.val[k]! := fun k hk => by
    rw [getElem!_of_lt]
  have u16_eq : ∀ (x y : U16), ¬ (x != y) = true → x = y := by
    intro x y hxy
    simpa only [bne_iff_ne, ne_eq, Decidable.not_not] using hxy
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · have : payload.length = len.val - 8 := payload_post1
    simp only [Slice.length] at this ⊢
    omega
  · have e : i2 = 8#u8 := byte_eq i2 8#u8 (by assumption)
    have : frame.val[12]! = i2 := by rw [i2_post, getElem!_of_lt]
    rw [this, e]; rfl
  · have e : i3 = 0#u8 := byte_eq i3 0#u8 (by assumption)
    have : frame.val[13]! = i3 := by rw [i3_post, getElem!_of_lt]
    rw [this, e]; rfl
  · have e : i4 = 69#u8 := byte_eq i4 69#u8 (by assumption)
    have : frame.val[14]! = i4 := by rw [i4_post, getElem!_of_lt]
    rw [this, e]; rfl
  · have e : i6 = 17#u8 := byte_eq i6 17#u8 (by assumption)
    have : frame.val[23]! = i6 := by
      rw [show (23 : Nat) = 14 + 9 from rfl, ← hh 9 (by omega), i6_post, getElem!_of_lt]
    rw [this, e]; rfl
  · intro k hk
    obtain ⟨_, hall⟩ := b_post.mp (by assumption)
    have hs : s.val = ip.val := by rw [s_post]; simp
    have hsl : s.length = 4 := by simp [Slice.length, hs]
    have := hall k (by omega)
    rw [hs, hh (16 + k) (by omega)] at this
    rw [show 30 + k = 14 + (16 + k) by omega]
    exact this
  · have e : i13 = port := u16_eq i13 port (by assumption)
    rw [← e, i13_post, hd 2 (by omega), hd 3 (by omega)]
  · have e : i10 = 0#u16 := u16_eq i10 0#u16 (by assumption)
    have h0 : i10.val = 0 := by rw [e]; rfl
    have hr : r = 65535 := by omega
    have hw : wordSum (nats header) % 65535 = 0 := by rw [← i10_post, hr]
    simpa only [nats, header_post] using hw
  · rw [payload_post, datagram_post]
    have : payload.length = len.val - 8 := payload_post1
    rw [this]
    simp only [List.slice, List.drop_take, List.drop_drop, List.take_take]
    congr 1
    omega

/-- **`arp_reply`.** For every frame, the translated `kcore::udp::arp_reply`
does not panic, and it answers only an Ethernet/IPv4 ARP request (opcode 1)
whose target address is `ip`. -/
theorem arp_reply_spec (frame : Slice U8) (mac : Array U8 6#usize) (ip : Array U8 4#usize) :
    udp.arp_reply frame mac ip ⦃ r => ∀ reply, r = some reply →
      42 ≤ frame.length ∧
      (∀ k < 10, frame.val[12 + k]! =
        [8#u8, 6#u8, 0#u8, 1#u8, 8#u8, 0#u8, 6#u8, 4#u8, 0#u8, 1#u8][k]!) ∧
      (∀ k < 4, frame.val[38 + k]! = ip.val[k]!) ⦄ := by
  unfold udp.arp_reply
  step*
  · simp_all
  · intro reply _
    obtain ⟨_, e1⟩ := b_post.mp (by assumption)
    obtain ⟨_, e2⟩ := b1_post.mp (by assumption)
    obtain ⟨h3, e3⟩ := b2_post.mp (by assumption)
    have hs : s.val = [8#u8, 6#u8] := by rw [s_post]; rfl
    have hs1 : s1.val = [0#u8, 1#u8, 8#u8, 0#u8, 6#u8, 4#u8, 0#u8, 1#u8] := by rw [s1_post]; rfl
    have hs2 : s2.val = ip.val := by simp [s2_post]
    have hl2 : s2.length = 4 := by simp [Slice.length, hs2]
    refine ⟨by omega, ?_, ?_⟩
    · intro k hk
      have e1' : ∀ k < 2, frame.val[12 + k]! = [8#u8, 6#u8][k]! := by
        intro k hk; have := e1 k (by simp [Slice.length, hs]; omega); rwa [hs] at this
      have e2' : ∀ k < 8, frame.val[14 + k]! = [0#u8, 1#u8, 8#u8, 0#u8, 6#u8, 4#u8, 0#u8, 1#u8][k]! := by
        intro k hk; have := e2 k (by simp [Slice.length, hs1]; omega); rwa [hs1] at this
      match k, hk with
      | 0, _ => exact e1' 0 (by omega)
      | 1, _ => exact e1' 1 (by omega)
      | 2, _ => exact e2' 0 (by omega)
      | 3, _ => exact e2' 1 (by omega)
      | 4, _ => exact e2' 2 (by omega)
      | 5, _ => exact e2' 3 (by omega)
      | 6, _ => exact e2' 4 (by omega)
      | 7, _ => exact e2' 5 (by omega)
      | 8, _ => exact e2' 6 (by omega)
      | 9, _ => exact e2' 7 (by omega)
      | _ + 10, h => omega
    · intro k hk
      have := e3 k (by omega)
      rwa [hs2] at this

end kcore.udp.proof
