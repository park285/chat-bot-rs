import fs from 'node:fs';
import { evaluationInputError } from './assertions.mjs';

function estimate(config, mode, currentOnly, caseId) {
  const providers = config.providers.filter((entry) => !currentOnly || entry.label === 'v4.5');
  const cases = config.tests.filter((test) =>
    (mode !== 'p0' || test.metadata.priority === 'P0') && (!caseId || test.metadata.case_id === caseId));
  if (config.prompts.length !== 1 || !providers.length || !cases.length ||
      (caseId && (cases.length !== 1 || !cases[0].description ||
        config.tests.filter((test) => test.description === cases[0].description).length !== 1))) {
    throw new Error('Expected one prompt and an unambiguous, nonempty evaluation selection');
  }
  let answers = 0;
  let simulatedUsers = 0;
  let judgments = 0;
  for (const test of cases) {
    const error = evaluationInputError(test.vars);
    if (error) throw new Error(error);
    const turns = test.vars.simulated_turns ?? test.vars.script?.turns?.length ?? test.vars.turns?.length ?? 1;
    if (!Number.isSafeInteger(turns) || turns < 1) throw new Error('Invalid turn count');
    const assertions = [...(config.defaultTest?.assert ?? []), ...(test.assert ?? [])];
    if (assertions.some((assertion) => !['javascript', 'llm-rubric'].includes(assertion.type))) {
      throw new Error('Unknown assertion cost');
    }
    const rubrics = assertions.filter((assertion) => assertion.type === 'llm-rubric').length;
    for (const provider of providers) {
      const simulated = Boolean(provider.config.simulatedUser);
      if (simulated !== (test.vars.simulated_turns !== undefined)) throw new Error('Simulator mismatch');
      answers += turns;
      if (simulated) simulatedUsers += turns;
      judgments += rubrics;
    }
  }
  const plan = {
    mode, caseId: caseId || null, cases: cases.length, providers: providers.map((entry) => entry.label),
    answers, simulatedUsers, judgments, plannedCalls: answers + simulatedUsers + judgments,
  };
  return { plan, description: cases[0].description };
}

const [mode, current, caseId, format] = process.argv.slice(2);
try {
  const config = JSON.parse(fs.readFileSync(0, 'utf8'));
  const { plan, description } = estimate(config, mode, current === 'true', caseId);
  const limit = process.env.PERSONA_MAX_CALLS;
  if (format === 'preflight' && limit !== undefined &&
      (!Number.isSafeInteger(Number(limit)) || plan.plannedCalls > Number(limit))) {
    throw new Error(`Planned calls (${plan.plannedCalls}) exceed the available call budget (${limit})`);
  }
  if (format === 'json') {
    console.log(JSON.stringify(plan));
  } else if (caseId) {
    const pattern = description.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    console.log(`^${pattern}$`);
  }
} catch (error) {
  console.error(`Persona plan: ${error.message}`);
  process.exitCode = 2;
}
