/-!
# INT8 offload chain: no overflow, outputs stay INT8

Model of the layer rule of `tools/offload/src/lib.rs` (`requant`) and of the
accumulation `acc = x · W` in INT32 used by the resident-model protocol
(`docs/G4_OFFLOAD.md`). A hand-written model, not a proof about the Rust or
Python code.

One layer is `x' = clamp((x·W + 2^(s-1)) >> s, -128, 127)`. We prove that with
`K ≤ 8192` the accumulator fits in 28 bits, that adding the rounding term still
fits in INT32 for any shift `1 ≤ s ≤ 30`, and that the output is INT8, so the same
bound holds for every layer of a chain.
-/

namespace RunuxSpec.OffloadChain

/-- Dot product of two integer vectors (the shorter one decides the length). -/
def dot : List Int → List Int → Int
  | x :: xs, w :: ws => x * w + dot xs ws
  | _, _ => 0

/-- An INT8 value, seen as an integer. -/
def I8 (x : Int) : Prop := -128 ≤ x ∧ x ≤ 127

theorem i8_abs (x : Int) (h : I8 x) : x.natAbs ≤ 128 := by
  unfold I8 at h; omega

theorem dot_abs_le (xs ws : List Int) (hx : ∀ x ∈ xs, x.natAbs ≤ 128)
    (hw : ∀ w ∈ ws, w.natAbs ≤ 128) : (dot xs ws).natAbs ≤ xs.length * 16384 := by
  induction xs generalizing ws with
  | nil => simp [dot]
  | cons x xs ih =>
    cases ws with
    | nil => simp [dot]
    | cons w ws =>
      have h1 := hx x (by simp)
      have h2 := hw w (by simp)
      have ih' := ih ws (fun y hy => hx y (by simp [hy])) (fun y hy => hw y (by simp [hy]))
      have hp : (x * w).natAbs ≤ 16384 := by
        rw [Int.natAbs_mul]
        calc x.natAbs * w.natAbs ≤ 128 * 128 := Nat.mul_le_mul h1 h2
          _ = 16384 := by omega
      have := Int.natAbs_add_le (x * w) (dot xs ws)
      simp only [dot, List.length_cons]
      omega

/-- INT8 inputs and weights, `K` terms: `|x·w| ≤ K · 2^14`. -/
theorem dot_i8_bound (xs ws : List Int) (hx : ∀ x ∈ xs, I8 x) (hw : ∀ w ∈ ws, I8 w) :
    (dot xs ws).natAbs ≤ xs.length * 16384 :=
  dot_abs_le xs ws (fun x hx' => i8_abs x (hx x hx')) (fun w hw' => i8_abs w (hw w hw'))

/-- With `K ≤ 8192` the accumulator satisfies `|acc| ≤ 2^27`. -/
theorem acc_le_2_27 (xs ws : List Int) (hx : ∀ x ∈ xs, I8 x) (hw : ∀ w ∈ ws, I8 w)
    (hk : xs.length ≤ 8192) : (dot xs ws).natAbs ≤ 2 ^ 27 := by
  have := dot_i8_bound xs ws hx hw
  have : xs.length * 16384 ≤ 8192 * 16384 := Nat.mul_le_mul_right _ hk
  have e : (2 : Nat) ^ 27 = 134217728 := by decide
  omega

theorem pow2_pos (n : Nat) : (0 : Int) < 2 ^ n := by exact_mod_cast Nat.two_pow_pos n

/-- `clamp((acc + 2^(s-1)) >> s, -128, 127)`; `/` on `Int` rounds down for a
positive divisor, as an arithmetic shift does. -/
def requant (acc : Int) (s : Nat) : Int :=
  max (-128) (min 127 ((acc + 2 ^ (s - 1)) / 2 ^ s))

theorem requant_i8 (acc : Int) (s : Nat) : I8 (requant acc s) := by
  unfold I8 requant; omega

/-- The rounding term does not overflow INT32: for `|acc| ≤ 2^27` and `1 ≤ s ≤ 30`,
`acc + 2^(s-1)` lies in `[-2^31, 2^31)`. -/
theorem round_fits_i32 (acc : Int) (s : Nat) (hs1 : 1 ≤ s) (hs2 : s ≤ 30)
    (ha : acc.natAbs ≤ 2 ^ 27) :
    -(2 ^ 31 : Int) ≤ acc + 2 ^ (s - 1) ∧ acc + 2 ^ (s - 1) < 2 ^ 31 := by
  have hn : 2 ^ (s - 1) ≤ 2 ^ 29 := Nat.pow_le_pow_right (by decide) (by omega)
  have hp : (2 : Int) ^ (s - 1) ≤ 2 ^ 29 := by exact_mod_cast hn
  have hq := pow2_pos (s - 1)
  have e27 : (2 : Int) ^ 27 = 134217728 := by decide
  have e29 : (2 : Int) ^ 29 = 536870912 := by decide
  have e31 : (2 : Int) ^ 31 = 2147483648 := by decide
  have ha' : acc.natAbs ≤ 134217728 := by
    have : (2 : Nat) ^ 27 = 134217728 := by decide
    omega
  omega

/-- Requantisation is monotone: a larger accumulator never gives a smaller output. -/
theorem requant_mono (a b : Int) (s : Nat) (h : a ≤ b) : requant a s ≤ requant b s := by
  unfold requant
  have hp := pow2_pos s
  have : (a + 2 ^ (s - 1)) / 2 ^ s ≤ (b + 2 ^ (s - 1)) / 2 ^ s :=
    Int.ediv_le_ediv hp (by omega)
  omega

/-- One layer maps INT8 inputs to INT8 outputs, so for every layer of a chain the
accumulator bound holds again: the chain is safe for any depth. -/
theorem layer_safe (xs ws : List Int) (s : Nat) (hx : ∀ x ∈ xs, I8 x) (hw : ∀ w ∈ ws, I8 w)
    (hk : xs.length ≤ 8192) (hs1 : 1 ≤ s) (hs2 : s ≤ 30) :
    (dot xs ws).natAbs ≤ 2 ^ 27 ∧
    (-(2 ^ 31 : Int) ≤ dot xs ws + 2 ^ (s - 1) ∧ dot xs ws + 2 ^ (s - 1) < 2 ^ 31) ∧
    I8 (requant (dot xs ws) s) :=
  ⟨acc_le_2_27 xs ws hx hw hk,
   round_fits_i32 _ s hs1 hs2 (acc_le_2_27 xs ws hx hw hk),
   requant_i8 _ s⟩

end RunuxSpec.OffloadChain
