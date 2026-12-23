import Lean

/-!
# Machine checks on the elaborated proofs

`scripts/aeneas/audit.py` writes a Lean file that imports every module `lake build` builds
(the proof libraries of `lakefile.lean` and the model package `RunuxSpec`) and calls
`KcoreAudit.main`. Everything below reads what Lean elaborated (the `.olean` files), not
the source text, so a theorem counts only if Lean compiled it, with the statement Lean
elaborated (`variable … include` binders, notations and coercions included).

`main` prints one JSON line per item, after the marker `AUDIT `:

* `theorem`: every theorem written in a proof or model module, with the axioms it depends on,
  as `#print axioms` prints them (`check_axioms.sh` writes `AXIOMS.txt` from them). Not
  listed: structure projections, the auxiliary theorems of the elaborator (`_proof_1`,
  `eq_1`, `match_1`, …) and the `mvcgen_spec` copy that Aeneas's `@[step]` attribute adds
  to a theorem.
* `decl`: every declaration with a source position in a proof module (first and last line);
  the mutation test maps a Lean error to the declaration that holds it.
* `refines`: the verdict on each theorem whose name ends in `_refines` (level N3); see `check`.

`fixtures` prints the verdicts for the `*_refines` theorems of the file being run
(`specs/aeneas/tests/N3Fixtures.lean`).
-/

open Lean Meta Elab

namespace KcoreAudit

/-- The modules to look at. -/
structure Config where
  /-- The modules of the translation (`Kcore`, `KcoreInt8`), written by Aeneas. -/
  generated : Array Name
  /-- The roots of the proof libraries (`KcoreProofs`, `KcoreInt8Proofs`): a module is a proof
  module when its name is one of them or starts with one of them. -/
  proofRoots : Array Name
  /-- The roots of the model package (`RunuxSpec`). -/
  modelRoots : Array Name

/-- Lean's three standard axioms. -/
def standardAxioms : Array Name := #[`propext, `Classical.choice, `Quot.sound]

/-- The line that `#print axioms n` prints (the same words and order as the command). -/
def axiomsLine (n : Name) (axs : Array Name) : String :=
  if axs.isEmpty then s!"'{n}' does not depend on any axioms"
  else s!"'{n}' depends on axioms: {(axs.qsort Name.lt).toList}"

/-- `m` is one of `roots` or a submodule of one. -/
def under (roots : Array Name) (m : Name) : Bool := roots.any (·.isPrefixOf m)

/-- The module that declares `n`; `none` for a declaration of the file being run. -/
def moduleOf? (env : Environment) (n : Name) : Option Name :=
  (env.getModuleIdxFor? n).map fun i => env.header.moduleNames[i.toNat]!

/-- A declaration written in a source file: it has a source position and it is not an internal
detail of the elaborator, a structure projection, or the `mvcgen_spec` copy of `@[step]`. -/
def isWritten (n : Name) : MetaM Bool := do
  let user := privateToUserName n
  if user.isInternalDetail then return false
  if user matches .str _ "mvcgen_spec" then return false
  if ← isProjectionFn n then return false
  return (← findDeclarationRanges? n).isSome

/-- A written declaration and where it is. -/
structure Decl where
  name : Name
  /-- `.anonymous` for the file being run. -/
  module : Name
  line : Nat
  endLine : Nat
  isTheorem : Bool

/-- The written declarations of the imported modules under `roots`, in module order and then in
source order. -/
def importedDecls (roots : Array Name) : MetaM (Array Decl) := do
  let env ← getEnv
  let mut out := #[]
  for i in [0:env.header.moduleNames.size] do
    let m := env.header.moduleNames[i]!
    unless under roots m do continue
    let mut here : Array Decl := #[]
    for c in env.header.moduleData[i]!.constants do
      if ← isWritten c.name then
        if let some r ← findDeclarationRanges? c.name then
          here := here.push { name := c.name, module := m, line := r.range.pos.line,
                              endLine := r.range.endPos.line, isTheorem := c matches .thmInfo _ }
    out := out ++ here.qsort (·.line < ·.line)
  return out

/-- The written theorems of the file being run, in source order. -/
def localTheorems : MetaM (Array Decl) := do
  let env ← getEnv
  let mut out := #[]
  for (n, c) in env.constants.map₂.toList do
    if (c matches .thmInfo _) && (← isWritten n) then
      if let some r ← findDeclarationRanges? n then
        out := out.push { name := n, module := .anonymous, line := r.range.pos.line,
                          endLine := r.range.endPos.line, isTheorem := true }
  return out.qsort (·.line < ·.line)

/-! ## Bounded proof attempts

The checks below try a few cheap tactics (to see that a statement is trivial or that
hypotheses contradict each other). Each attempt has its own heartbeat budget, and a failure,
an error or a timeout only means "not shown". -/

/-- Run `x` with a fresh budget of `n` thousand heartbeats; on any exception, `fallback`. -/
def bounded {α : Type} (fallback : α) (x : MetaM α) (n : Nat := 50000) : MetaM α := do
  let s ← saveState
  tryCatchRuntimeEx
    (withCurrHeartbeats <|
      withTheReader Core.Context (fun c => { c with maxHeartbeats := n * 1000 }) x)
    (fun _ => do s.restore; pure fallback)

/-- The goals left by `tac` on a new goal `goal` (in the current local context); `none` when the
tactic fails. -/
def runTactic (goal : Expr) (tac : TSyntax `tactic) : MetaM (Option (List MVarId)) :=
  bounded none do
    let g ← mkFreshExprMVar goal
    let gs ← Term.TermElabM.run' (Tactic.run g.mvarId! (Tactic.evalTactic tac))
    return some gs

/-- A tactic of the environment being checked, parsed at run time (`tauto` comes with Mathlib,
which the proofs import and this file does not); `none` when it does not parse. -/
def tacticOf? (src : String) : MetaM (Option (TSyntax `tactic)) := do
  match Parser.runParserCategory (← getEnv) `tactic src with
  | .ok stx => return some ⟨stx⟩
  | .error _ => return none

/-- `simp` proves `p` from no hypothesis: `p` holds whatever its free variables are. -/
def simpProves (p : Expr) : MetaM Bool := do
  match ← runTactic p (← `(tactic| (simp; done))) with
  | some [] => return true
  | _ => return false

/-- `p` after `simp` (no hypotheses used); `none` when `simp` proves it. -/
def simpNormal (p : Expr) : MetaM (Option Expr) := do
  match ← runTactic p (← `(tactic| try simp)) with
  | some [] => return none
  | some (g :: _) => return some (← instantiateMVars (← g.getType))
  | none => return some p

/-- A tactic of the list proves `False` from the hypotheses in context: its name. -/
def refutes : MetaM (Option String) := do
  let attempts : List (String × TSyntax `tactic) :=
    [("contradiction", ← `(tactic| contradiction)),
     ("simp_all", ← `(tactic| (simp_all; done))),
     ("omega", ← `(tactic| omega)),
     ("decide", ← `(tactic| decide))]
  for (name, tac) in attempts do
    if let some [] ← runTactic (mkConst ``False) tac then return some name
  return none

/-- `p` for all values of the variables of the context, without the hypotheses:
`∀ W b m i r, p` (a variable whose type needs a hypothesis makes this fail). -/
def closeWithoutHyps (p : Expr) : MetaM Expr := do
  let mut vars := #[]
  for d in ← getLCtx do
    if d.isImplementationDetail then continue
    unless ← isProp d.type do vars := vars.push d.toExpr
  mkForallFVars vars p

/-- A tactic of the list proves `p` for all values of its variables, using no hypothesis:
`p` is trivial. -/
def trivialProp (p : Expr) : MetaM Bool := do
  let some goal ← bounded none (some <$> closeWithoutHyps p) | return false
  let attempts : List (TSyntax `tactic) :=
    [← `(tactic| trivial), ← `(tactic| (simp; done)), ← `(tactic| decide)] ++
      (← tacticOf? "tauto").toList
  withLCtx {} {} do
    for tac in attempts do
      if let some [] ← runTactic goal (← `(tactic| (intros; $tac:tactic))) then return true
    return false

/-! ## The N3 check

A theorem `<fn>_refines` is credited when (the reason of the first failure otherwise):

1. its proof depends on `propext`, `Classical.choice`, `Quot.sound` only;
2. its statement, after the `∀` binders, is `f args ⦃ r => post ⦄` or one of `Initial`,
   `Observes`, `Refines` of `KcoreProofs/Refinement.lean`, as the whole statement (a
   disjunction `… ∨ True` is not that form);
3. `f` is a definition of the translation named `kcore.<module>.….<fn>`, not a loop that Aeneas
   generated, with a state: a `self` argument (`obs` if it returns no value of the state's
   type, `mut` if it returns one) or, without `self`, a result of a translated type (`init`);
4. the relation `R` has certificates among the theorems of the proof modules:
   `∀ ps, Functional (R ps)` and a closed `Distinguishes (R ts)` (`Refinement.lean`);
5. a method has a hypothesis `R ps self a` with `a` bound; the postcondition (with `Sim`
   unfolded and in `simp` normal form) mentions `a`, constrains the result, and for `mut`
   relates the new state by the same `R`; a constructor relates its result by `R`;
6. the model step (the postcondition, the model function of `Observes`/`Refines`, the initial
   state of `Initial`) uses a definition of the model package, not only its types;
7. nothing is trivial: the postcondition, the result relation and the refusal predicate are
   not proved by `simp` or `tauto` without hypotheses, and `contradiction`, `simp_all`, `omega`
   or `decide` do not prove `False` from the hypotheses (a vacuous statement).

These checks are necessary, not sufficient: `scripts/aeneas/mutation_test.py` checks that the
credited theorems notice a changed behaviour. -/

/-- What the N3 check says about a theorem named `<fn>_refines`. -/
structure Verdict where
  thm : Name
  module : Name := .anonymous
  line : Nat := 0
  /-- `wp` (`f args ⦃ r => post ⦄`), `Initial`, `Observes` or `Refines`. -/
  form : String := ""
  /-- The translated function (a definition of `Kcore.lean`). -/
  function : Name := .anonymous
  rustModule : String := ""
  rustFn : String := ""
  /-- `init` (a constructor), `obs` (a `&self` method), `mut` (returns the new state). -/
  kind : String := ""
  relation : Name := .anonymous
  /-- Empty: credited. Otherwise why not. -/
  reason : String := ""
  /-- The declarations of the proof modules the theorem uses, itself included (accepted theorems). -/
  deps : Array Name := #[]

/-- Certificates of the relations: relation constant ↦ (`Functional` for all its parameters,
`Distinguishes` for one instance). -/
abbrev Certificates := Std.HashMap Name (Option Name × Option Name)

/-- The check stops at the first reason. -/
abbrev CheckM := ExceptT String MetaM

/-- Stop the check with `why`. -/
def bail {α : Type} (why : String) : CheckM α := throwThe String why

/-- The relation constant and its parameters in `R ps` (or `fun c a => R ps c a`). -/
def relHead? (rel : Expr) : Option (Name × Array Expr) :=
  let rel := rel.eta
  rel.getAppFn.constName?.map fun n => (n, rel.getAppArgs)

/-- The certificates of the relations among the theorems `thms`: `∀ ps, Functional (R ps)` with
the parameters exactly the bound variables (no hypothesis), and a closed `Distinguishes (R ts)`. -/
def certificates (thms : Array Name) : MetaM Certificates := do
  let mut out : Certificates := {}
  for t in thms do
    let ci ← getConstInfo t
    let found ← forallTelescope ci.type fun ys concl => do
      if concl.isAppOfArity `kcore.refinement.Functional 3 then
        if let some (r, ps) := relHead? concl.appArg! then
          if ps.size == ys.size && (ps.zip ys).all (fun (p, y) => p == y) then
            return some (r, true)
      if concl.isAppOfArity `kcore.refinement.Distinguishes 3 && ys.isEmpty then
        if let some (r, _) := relHead? concl.appArg! then
          return some (r, false)
      return none
    if let some (r, isFunctional) := found then
      let (f, d) := out.getD r (none, none)
      out := out.insert r (if isFunctional then (f <|> some t, d) else (f, d <|> some t))
  return out

/-- Why the relation `r` cannot be used, or `none`. -/
def certified (certs : Certificates) (r : Name) : Option String :=
  match certs.get? r with
  | some (some _, some _) => none
  | some (some _, none) => some s!"relation `{r}` has no `Distinguishes` certificate"
  | some (none, _) => some s!"relation `{r}` has no `Functional` certificate for all its parameters"
  | none => some s!"relation `{r}` has no certificate: prove `Functional ({r} …)` for all its \
      parameters and `Distinguishes ({r} …)` for one instance (KcoreProofs/Refinement.lean)"

/-- `fun (x, y) => …` and `x y => …` of `⦃ ⦄`, applied: `uncurry g x` becomes `g x.1 x.2`. -/
def expandUncurry (e : Expr) : MetaM Expr :=
  Meta.transform e (post := fun e => do
    if e.isAppOfArity `Aeneas.Std.WP.uncurry' 5 || e.isAppOfArity `Aeneas.Std.uncurry 5 then
      let x := e.getArg! 4
      let e' := (mkApp2 (e.getArg! 3) (← mkAppM ``Prod.fst #[x]) (← mkAppM ``Prod.snd #[x])).headBeta
      return .visit e'
    return .continue)

/-- `e` is the variable `r` followed by `.1`/`.2` projections: `r` and the path
(`false` = `.1`, `true` = `.2`). -/
partial def projPath? (e : Expr) : Option (FVarId × List Bool) :=
  match e with
  | .fvar id => some (id, [])
  | .mdata _ e => projPath? e
  | .proj ``Prod i s => (projPath? s).map fun (id, p) => (id, p ++ [i == 1])
  | _ =>
    if e.isAppOfArity ``Prod.fst 3 then (projPath? e.appArg!).map fun (id, p) => (id, p ++ [false])
    else if e.isAppOfArity ``Prod.snd 3 then (projPath? e.appArg!).map fun (id, p) => (id, p ++ [true])
    else none

/-- The components of a product type `T₁ × (T₂ × …)` and the projections that reach each one. -/
partial def prodLeaves (t : Expr) (path : List Bool := []) : List (Expr × List Bool) :=
  if t.isAppOfArity ``Prod 2 then
    prodLeaves t.appFn!.appArg! (path ++ [false]) ++ prodLeaves t.appArg! (path ++ [true])
  else [(t, path)]

/-- What the checks need to know about a translated function. -/
structure FnShape where
  name : Name
  rustModule : String
  rustFn : String
  kind : String
  /-- The position of `self` among the explicit and implicit arguments. -/
  selfIdx : Option Nat := none
  /-- `mut`: the projections of the returned tuple that reach the new state, and the others. -/
  statePath : List Bool := []
  resultPaths : List (List Bool) := []

/-- An Aeneas loop (`f_loop`, `f_loop0`, `….body`): not a Rust function. -/
def isLoopPart (s : String) : Bool :=
  s == "body" || match s.splitOn "_loop" with
    | [] | [_] => false
    | parts => parts.getLast!.all Char.isDigit

/-- The shape of the translated function `f`, which the theorem `<fn>_refines` is about. -/
def fnShape (cfg : Config) (f : Name) (fn : String) : CheckM FnShape := do
  let env ← getEnv
  let some mod := moduleOf? env f
    | bail s!"`{f}` is not a function of the translation (it is declared in this file)"
  unless cfg.generated.contains mod do
    bail s!"`{f}` is not a function of the translation ({cfg.generated.toList}); it comes from `{mod}`"
  let parts := (privateToUserName f).components.map toString
  unless parts.length ≥ 3 && parts.head! == "kcore" do
    bail s!"`{f}` is not named `kcore.<module>.….<function>`"
  unless parts.getLast! == fn do
    bail s!"the statement is about `{f}`, not about a function named `{fn}`"
  if parts.any isLoopPart then
    bail s!"`{f}` is a loop that Aeneas generated, not a Rust function"
  let base : FnShape := { name := f, rustModule := parts[1]!, rustFn := fn, kind := "" }
  let ty := (← getConstInfo f).type
  forallTelescope ty fun xs ret => do
    unless ret.isAppOfArity `Aeneas.Std.Result 1 do
      bail s!"`{f}` does not return a `Result`"
    let τ := ret.appArg!
    let mut selfIdx : Option Nat := none
    for i in [0:xs.size] do
      if (← xs[i]!.fvarId!.getDecl).userName == `self then selfIdx := some i
    match selfIdx with
    | some i =>
      let some S := (← inferType xs[i]!).getAppFn.constName?
        | bail s!"the type of `self` in `{f}` is not a named type"
      let leaves := prodLeaves τ
      let isState := fun (t : Expr) => t.getAppFn.isConstOf S
      match leaves.filter (isState ·.1) with
      | [] => return { base with kind := "obs", selfIdx }
      | [(_, p)] =>
        return { base with kind := "mut", selfIdx, statePath := p,
                           resultPaths := (leaves.filter (!isState ·.1)).map (·.2) }
      | _ => bail s!"`{f}` returns several values of its state type (not supported)"
    | none =>
      let isTranslatedType := match τ.getAppFn.constName? with
        | some S => (moduleOf? env S).any (cfg.generated.contains ·)
        | none => false
      unless isTranslatedType do
        bail s!"`{f}` has no state (no `self`, and it does not build a translated type): \
          nothing to relate by a relation"
      return { base with kind := "init" }

/-- The model is used: `e` calls a definition declared under `cfg.modelRoots` that is not a type
(a binder `m : Frames.Map` alone does not count; `Frames.reserve m i` does). -/
def usesModel (cfg : Config) (e : Expr) : MetaM Bool := do
  let env ← getEnv
  e.getUsedConstants.anyM fun n => do
    unless (moduleOf? env n).any (under cfg.modelRoots) do return false
    let isTypeFormer ← forallTelescope (← getConstInfo n).type fun _ body => pure body.isSort
    return !isTypeFormer

/-- A subterm `R ps s a` of `e` with `R` a certified relation and `s` the component `path` of `r`. -/
def relOn? (certs : Certificates) (e : Expr) (r : FVarId) (path : List Bool) : Option Name :=
  let hit := e.find? fun s =>
    match s.getAppFn.constName? with
    | some n =>
      certs.contains n && s.getAppNumArgs ≥ 2 &&
        (projPath? (s.getArg! (s.getAppNumArgs - 2))) == some (r, path)
    | none => false
  hit.bind (·.getAppFn.constName?)

/-- The components of `r` that `e` uses, as maximal projection chains (`r.2.1` counts as
`[true, false]`, not also as `r`). -/
partial def pathsOf (e : Expr) (r : FVarId) : List (List Bool) :=
  match projPath? e with
  | some (id, p) => if id == r then [p] else []
  | none => match e with
    | .app f a => pathsOf f r ++ pathsOf a r
    | .lam _ t b _ | .forallE _ t b _ => pathsOf t r ++ pathsOf b r
    | .letE _ t v b _ => pathsOf t r ++ pathsOf v r ++ pathsOf b r
    | .mdata _ b | .proj _ _ b => pathsOf b r
    | _ => []

/-- `e` uses one of the components `paths` of `r`, or `r` as a whole. -/
def mentionsPaths (e : Expr) (r : FVarId) (paths : List (List Bool)) : Bool :=
  (pathsOf e r).any fun p => paths.any fun q => p.isPrefixOf q || q.isPrefixOf p

/-- The hypothesis `h : R ps c a` on the state `c` with `a` a bound variable: `(R, a)`. -/
def findRelHyp (certs : Certificates) (xs : Array Expr) (c : Expr) : CheckM (Name × Expr) := do
  let mut seen : Option Name := none
  for x in xs do
    let t ← instantiateMVars (← inferType x)
    let n := t.getAppNumArgs
    let some r := t.getAppFn.constName? | continue
    if n < 2 || t.getArg! (n - 2) != c then continue
    let a := t.getArg! (n - 1)
    unless a.isFVar && xs.contains a do continue
    if (certified certs r).isNone then return (r, a)
    seen := some r
  match seen with
  | some r => bail ((certified certs r).getD "")
  | none => bail s!"no hypothesis `R {← ppExpr c} a` relating the state passed as `self` to a \
      model state (a bound variable)"

/-- `f args ⦃ r => post ⦄` (the Aeneas specification form). -/
def checkWP (cfg : Config) (certs : Certificates) (fn : String) (xs : Array Expr)
    (prog post : Expr) : CheckM (FnShape × Name) := do
  let some f := prog.getAppFn.constName?
    | bail "the program in `… ⦃ … ⦄` is not a call of a named function"
  let sh ← fnShape cfg f fn
  let args := prog.getAppArgs
  let resTy ← whnfR (← inferType prog)
  unless resTy.isAppOfArity `Aeneas.Std.Result 1 do bail "the program does not have a `Result` type"
  withLocalDeclD `r resTy.appArg! fun rv => do
    let r := rv.fvarId!
    -- the postcondition applied to `r`, with `Sim` of the template unfolded
    let body ← expandUncurry (← Core.betaReduce (← deltaExpand (mkApp post rv).headBeta
      (· == `kcore.refinement.Sim)))
    let some body' ← simpNormal body
      | bail "the postcondition holds for every result (`simp` proves it): it says nothing \
          about the call"
    if ← trivialProp body' then
      bail "the postcondition holds for every result (`tauto` proves it): it says nothing \
        about the call"
    unless ← usesModel cfg body' do
      bail s!"the postcondition uses no definition of the model ({cfg.modelRoots.toList})"
    if sh.kind == "init" then
      let some rel := relOn? certs body' r [] | do
        let anyRel := (body'.find? fun s => s.getAppNumArgs ≥ 2 &&
          projPath? (s.getArg! (s.getAppNumArgs - 2)) == some (r, [])).bind (·.getAppFn.constName?)
        match anyRel with
        | some n => if let some why := certified certs n then bail why
                    else bail "the postcondition does not relate the new state to a model state"
        | none => bail "the postcondition does not apply a relation to the new state `r`"
      return (sh, rel)
    let some i := sh.selfIdx | bail "internal: method without `self`"
    unless i < args.size do bail "the call does not pass `self`"
    let c := args[i]!
    unless c.isFVar && xs.contains c do
      bail "the call does not pass a universally quantified state as `self`"
    let (rel, a) ← findRelHyp certs xs c
    unless body'.containsFVar a.fvarId! do
      bail s!"the postcondition does not mention the model state `{← ppExpr a}`"
    if sh.kind == "obs" then
      unless body'.containsFVar r do bail "the postcondition does not constrain the result"
      return (sh, rel)
    let some rel' := relOn? certs body' r sh.statePath
      | bail "the postcondition does not apply the relation of the hypothesis to the new state"
    unless rel' == rel do
      bail s!"the new state is related by `{rel'}`, the old one by `{rel}`: the same relation \
        is needed on both sides"
    unless sh.resultPaths.isEmpty || mentionsPaths body' r sh.resultPaths do
      bail "the postcondition does not constrain the returned value"
    return (sh, rel)

/-- `f` is `fun c => F … c …` with `c` passed as `self` of the translated `F`. -/
def fnOfLambda (cfg : Config) (fn : String) (f : Expr) : CheckM FnShape := do
  lambdaTelescope (← etaExpand f) fun ys body => do
    let body := body.headBeta
    unless ys.size == 1 do bail "the operation is not a function of the state alone"
    let some F := body.getAppFn.constName?
      | bail "the operation is not a call of a named function"
    let sh ← fnShape cfg F fn
    let some i := sh.selfIdx
      | bail s!"`{F}` has no `self`: use `Initial` for a constructor"
    unless body.getAppArgs[i]? == some ys[0]! do
      bail s!"the state is not passed to `{F}` as `self`"
    return sh

/-- A unit type: its values carry no information. -/
def isUnitType (t : Expr) : Bool := t.isConstOf ``Unit || t.isConstOf ``PUnit

/-- `q` (a predicate on the Rust result `u`, and on the model's value) is not trivial and
depends on `u`; skipped when the result type is `Unit`. -/
def checkResultPred (what : String) (q : Expr) : CheckM Unit := do
  forallTelescope (← inferType q) fun uv _ => do
    if uv.isEmpty then bail s!"the {what} takes no argument"
    if isUnitType (← inferType uv[0]!) then return
    let p := (mkAppN q uv).headBeta
    if ← trivialProp p then
      bail s!"the {what} `{← ppExpr q}` holds for every value: it says nothing about the result"
    match ← simpNormal p with
    | none => bail s!"the {what} `{← ppExpr q}` holds for every value (`simp` proves it)"
    | some p' =>
      unless p'.containsFVar uv[0]!.fvarId! do
        bail s!"the {what} `{← ppExpr q}` does not depend on the Rust result"

/-- `Initial R e a₀`, `Observes R Q f g` or `Refines R Q refused f g` of `Refinement.lean`. -/
def checkGeneric (cfg : Config) (certs : Certificates) (fn : String) (concl : Expr) :
    CheckM (FnShape × Name) := do
  let args := concl.getAppArgs
  let relOf (R : Expr) : CheckM Name := do
    let some (rel, _) := relHead? R | bail "the relation is not a named constant"
    if let some why := certified certs rel then bail why
    return rel
  if concl.isAppOfArity `kcore.refinement.Initial 5 then
    let some F := args[3]!.getAppFn.constName? | bail "`Initial` is not about a named function"
    let sh ← fnShape cfg F fn
    unless sh.kind == "init" do bail s!"`Initial` is for a constructor; `{F}` takes `self`"
    let rel ← relOf args[2]!
    unless ← usesModel cfg args[4]! do
      bail s!"the initial model state uses no definition of the model ({cfg.modelRoots.toList})"
    return (sh, rel)
  if concl.isAppOfArity `kcore.refinement.Observes 8 then
    let sh ← fnOfLambda cfg fn args[6]!
    unless sh.kind == "obs" do
      bail s!"`Observes` is for a method that returns no new state; `{sh.name}` does"
    let rel ← relOf args[4]!
    checkResultPred "result relation" args[5]!
    unless ← usesModel cfg args[7]! do
      bail s!"the model step uses no definition of the model ({cfg.modelRoots.toList})"
    return (sh, rel)
  if concl.isAppOfArity `kcore.refinement.Refines 9 then
    let sh ← fnOfLambda cfg fn args[7]!
    unless sh.kind == "mut" && sh.statePath == [true] && sh.resultPaths == [[false]] do
      bail s!"`Refines` is for a method that returns a value and the new state; \
        `{sh.name}` does not"
    let rel ← relOf args[4]!
    checkResultPred "result relation" args[5]!
    checkResultPred "refusal predicate" args[6]!
    unless ← usesModel cfg args[8]! do
      bail s!"the model step uses no definition of the model ({cfg.modelRoots.toList})"
    return (sh, rel)
  bail "the statement is neither `f args ⦃ r => post ⦄` nor `Initial`, `Observes` or \
    `Refines` (as the whole statement, after the `∀` binders)"

/-- The declarations of the proof modules (or of the file being run) that `thm` uses, itself
included. -/
def depsOf (cfg : Config) (thm : Name) : MetaM (Array Name) := do
  let env ← getEnv
  let inScope := fun (n : Name) => match moduleOf? env n with
    | some m => under cfg.proofRoots m
    | none => true
  let mut seen : NameSet := ({} : NameSet).insert thm
  let mut todo := #[thm]
  let mut out := #[]
  while h : todo.size > 0 do
    let n := todo[todo.size - 1]
    todo := todo.pop
    out := out.push n
    let some ci := env.find? n | continue
    for c in ci.getUsedConstantsAsSet do
      if !seen.contains c && inScope c then
        seen := seen.insert c
        todo := todo.push c
  return out.qsort Name.lt

/-- The verdict on the theorem `d`, whose name ends in `_refines`. -/
def check (cfg : Config) (certs : Certificates) (d : Decl) : MetaM Verdict :=
  withoutModifyingState do
  let user := privateToUserName d.name
  let fn := (user.getString!.dropEnd "_refines".length).toString
  let v : Verdict := { thm := user, module := d.module, line := d.line }
  let axs ← collectAxioms d.name
  let bad := axs.filter (!standardAxioms.contains ·)
  unless bad.isEmpty do
    return { v with reason := s!"the proof depends on {bad.toList} (only {standardAxioms.toList})" }
  let ci ← getConstInfo d.name
  let res ← forallTelescope ci.type fun xs concl => do
    let concl ← instantiateMVars concl
    let r : Except String (String × FnShape × Name) ← ExceptT.run do
      let (form, sh, rel) ←
        if concl.isAppOfArity `Aeneas.Std.WP.spec 3 then
          pure ("wp", ← checkWP cfg certs fn xs concl.appFn!.appArg! concl.appArg!)
        else
          pure (concl.getAppFn.constName?.map (·.getString!) |>.getD "", ← checkGeneric cfg certs fn concl)
      if let some tac ← refutes then
        bail s!"the hypotheses contradict each other (`{tac}` proves `False` from them): the \
          statement is vacuous"
      return (form, sh, rel)
    return r
  match res with
  | .error why => return { v with reason := why }
  | .ok (form, sh, rel) =>
    return { v with form, function := sh.name, rustModule := sh.rustModule, rustFn := sh.rustFn,
                    kind := sh.kind, relation := rel, deps := ← depsOf cfg d.name }

/-! ## Output -/

/-- Print one JSON object after the marker. -/
def emit (j : Json) : IO Unit := IO.println s!"AUDIT {j.compress}"

/-- A name for the JSON output: `""` for none (the file being run has no module name). -/
def nameStr (n : Name) : String := if n.isAnonymous then "" else toString n

def verdictJson (v : Verdict) : Json :=
  Json.mkObj [("kind", "refines"), ("theorem", nameStr v.thm), ("module", nameStr v.module),
    ("line", v.line), ("form", v.form), ("function", nameStr v.function),
    ("rust_module", v.rustModule), ("rust_fn", v.rustFn), ("fn_kind", v.kind),
    ("relation", nameStr v.relation), ("ok", v.reason.isEmpty), ("reason", v.reason),
    ("deps", toJson (v.deps.map (toString ∘ privateToUserName)))]

/-- Theorems, declarations and N3 verdicts of the imported proof and model modules. -/
def main (generated proofRoots modelRoots : Array Name) : MetaM Unit := do
  let cfg : Config := { generated, proofRoots, modelRoots }
  let decls ← importedDecls (proofRoots ++ modelRoots)
  for d in decls do
    if d.isTheorem then
      let user := privateToUserName d.name
      let axs ← collectAxioms d.name
      emit <| Json.mkObj [("kind", "theorem"), ("name", toString user),
        ("module", toString d.module), ("line", d.line),
        ("axioms", toJson ((axs.qsort Name.lt).map toString)), ("print", axiomsLine user axs)]
    if under proofRoots d.module then
      emit <| Json.mkObj [("kind", "decl"), ("name", toString (privateToUserName d.name)),
        ("module", toString d.module), ("line", d.line), ("end_line", d.endLine)]
  let proofThms := decls.filter fun d => d.isTheorem && under proofRoots d.module
  let certs ← certificates (proofThms.map (·.name))
  for d in proofThms do
    if (privateToUserName d.name).getString!.endsWith "_refines" then
      emit (verdictJson (← check cfg certs d))

/-- What `fnShape` says about each function of `fns`, for the tests (the name rules: any number
of components between the module and the function, `impl` and `Insts` included; loops refused). -/
def shapes (generated proofRoots modelRoots : Array Name) (fns : Array (Name × String)) :
    MetaM Unit := do
  let cfg : Config := { generated, proofRoots, modelRoots }
  for (f, fn) in fns do
    let r ← (fnShape cfg f fn).run
    emit <| Json.mkObj <| match r with
      | .ok sh => [("kind", "shape"), ("function", toString f), ("ok", true),
                   ("rust_module", sh.rustModule), ("rust_fn", sh.rustFn), ("fn_kind", sh.kind)]
      | .error why => [("kind", "shape"), ("function", toString f), ("ok", false), ("reason", why)]

/-- The verdicts on the `*_refines` theorems of the file being run (the certificates may come
from the proof modules or from this file). -/
def fixtures (generated proofRoots modelRoots : Array Name) : MetaM Unit := do
  let cfg : Config := { generated, proofRoots, modelRoots }
  let imported := (← importedDecls proofRoots).filter (·.isTheorem)
  let here ← localTheorems
  let certs ← certificates ((imported ++ here).map (·.name))
  for d in here do
    if (privateToUserName d.name).getString!.endsWith "_refines" then
      emit (verdictJson (← check cfg certs d))

end KcoreAudit
