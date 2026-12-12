//! The models of the energy management plan, `akkudoktoreos/core/emplan.py`, ported by hand
//! on `eos-pydantic`, with the date fields of `eos-pydantic-time` and the base model of
//! `eos-coremodel`.
//!
//! Reference: Akkudoktor-EOS on Python 3.13.13 with pydantic 2.14.4. Every item names the
//! Python class or function it reproduces; `rust/PORTING.md` (section `eos-emplan`) lists the
//! rules, the golden case that proves each and what is left out.

pub mod emplan;
