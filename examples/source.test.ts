// @ts-nocheck
test('simple test', (arg) => {expect(arg).toBeDefined()})

test('another test', () => {
  expect(1 + 1).toBe(2);
});

function helper(a: number, b: number) {
  return a + b;
}

const double = (x: number) => x * 2;
