# Bundle trigger evals

`evals/evals.json` holds the realistic trigger-eval prompts for the
`uc-autonomous-login` skill bundle. Each eval records:

- `prompt`: a realistic user request that should select a specific skill;
- `expected_skill`: the skill that should trigger first (or `none` for
  out-of-scope requests);
- `expected_output` and `expectations`: what a correct run should cover.

Use these prompts to test triggering accuracy whenever a skill description
changes:

1. Validate every skill's frontmatter with skill-creator's
   `scripts/quick_validate.py`.
2. Run the prompts through the target agent's trigger mechanism or a
   skill-creator `run_eval.py` setup when the Claude CLI is available.
3. Compare the chosen skill against `expected_skill` and check for overlaps
   between adjacent skills (for example, new route build vs. self-healing,
   or capability audit vs. challenge forge).
4. Update descriptions so trigger phrases and negative boundaries are
   explicit, then re-run the same prompts.

The canonical skill files are under `skills/`. After changing a skill, run
`scripts/sync-autonomous-login-bundle.sh` to refresh the plugin bundle.
