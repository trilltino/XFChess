// @vitest-environment node
import { afterEach, describe, expect, it, vi } from "vitest";
import { Buffer } from "buffer";
import { ComputeBudgetProgram, Keypair, Transaction, TransactionMessage, VersionedTransaction, PublicKey } from "@solana/web3.js";
import { assertWalletAddress, describeTransactionChange, validateSignedTransaction, validateMessageSignature } from "./transactions";
import { refreshBlockhash, withTimeout } from "./bridge";
import nacl from "tweetnacl";
import { connectExtension } from "./extension";

const hash = new PublicKey(new Uint8Array(32).fill(7)).toBase58();
const encode = (tx: Transaction | VersionedTransaction) => Buffer.from(tx instanceof Transaction
  ? tx.serialize({ requireAllSignatures: false, verifySignatures: false }) : tx.serialize()).toString("base64");

function fixture(versioned: boolean, deferredServer = false) {
  const wallet = Keypair.generate();
  const local = Keypair.generate();
  const instruction = {
    programId: new PublicKey(new Uint8Array(32).fill(8)),
    keys: [{ pubkey: local.publicKey, isSigner: true, isWritable: false }],
    data: Buffer.from([1]),
  };
  const tx = versioned ? new VersionedTransaction(new TransactionMessage({
    payerKey: wallet.publicKey, recentBlockhash: hash, instructions: [instruction],
  }).compileToV0Message()) : new Transaction({ feePayer: wallet.publicKey, recentBlockhash: hash }).add(instruction);
  if (!deferredServer) {
    if (tx instanceof Transaction) tx.partialSign(local);
    else tx.sign([local]);
  }
  const original = encode(tx);
  if (tx instanceof Transaction) tx.partialSign(wallet);
  else tx.sign([wallet]);
  return { tx, original, wallet, local };
}

// What a real extension returns: the same transaction, but built with the
// extension's own copy of web3.js, so `instanceof` this page's classes is false.
function fromAnotherWeb3<T extends object>(tx: T): T {
  const ownCopy = Object.create(Object.prototype, Object.getOwnPropertyDescriptors(Object.getPrototypeOf(tx)));
  return Object.setPrototypeOf(tx, ownCopy);
}

afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

describe.each([false, true])("transaction signing (versioned=%s)", versioned => {
  it("adapts extension signing without losing transaction type or local signatures", async () => {
    const { original, wallet } = fixture(versioned);
    vi.stubGlobal("window", { phantom: { solana: {
      publicKey: wallet.publicKey,
      connect: async () => ({ publicKey: wallet.publicKey }),
      signTransaction: async (tx: Transaction | VersionedTransaction) => {
        expect(tx instanceof VersionedTransaction).toBe(versioned);
        if (tx instanceof Transaction) tx.partialSign(wallet);
        else tx.sign([wallet]);
        return tx;
      },
    } } });
    const source = await connectExtension("phantom");
    const signed = await source.signTransaction(Buffer.from(original, "base64"));
    expect(() => validateSignedTransaction(original, Buffer.from(signed).toString("base64"), source.pubkey)).not.toThrow();
  });
  it("validates wallet approval while preserving the local signature", () => {
    const { tx, original, wallet } = fixture(versioned);
    expect(() => validateSignedTransaction(original, encode(tx), wallet.publicKey.toBase58())).not.toThrow();
  });

  it("accepts wallet approval before the server session co-signs", () => {
    const { tx, original, wallet } = fixture(versioned, true);
    expect(() => validateSignedTransaction(original, encode(tx), wallet.publicKey.toBase58())).not.toThrow();
    expect(() => validateSignedTransaction(original, original, wallet.publicKey.toBase58())).toThrow(/invalid/);
  });

  it("serializes an extension response with a deferred server signature", async () => {
    const { original, wallet } = fixture(versioned, true);
    vi.stubGlobal("window", { phantom: { solana: {
      publicKey: wallet.publicKey,
      connect: async () => ({ publicKey: wallet.publicKey }),
      signTransaction: async (tx: Transaction | VersionedTransaction) => {
        if (tx instanceof Transaction) tx.partialSign(wallet);
        else tx.sign([wallet]);
        const returned = fromAnotherWeb3(tx);
        expect(returned instanceof Transaction || returned instanceof VersionedTransaction).toBe(false);
        return returned;
      },
    } } });
    const source = await connectExtension("phantom");
    const signed = await source.signTransaction(Buffer.from(original, "base64"));
    expect(() => validateSignedTransaction(original, Buffer.from(signed).toString("base64"), source.pubkey)).not.toThrow();
  });

  it("rejects stripping an existing server signature", () => {
    const { tx, original, wallet } = fixture(versioned);
    const signed = VersionedTransaction.deserialize(Buffer.from(encode(tx), "base64"));
    signed.signatures[1] = new Uint8Array(64);
    expect(() => validateSignedTransaction(original, encode(signed), wallet.publicKey.toBase58())).toThrow(/invalid|replaced/);
  });

  it("rejects a wallet that changes the blockhash", () => {
    const { tx, original, wallet } = fixture(versioned);
    if (tx instanceof Transaction) tx.recentBlockhash = wallet.publicKey.toBase58();
    else tx.message.recentBlockhash = wallet.publicKey.toBase58();
    expect(() => validateSignedTransaction(original, encode(tx), wallet.publicKey.toBase58())).toThrow(/changed/);
  });

  it("rejects missing or invalid signatures", () => {
    const { original, wallet } = fixture(versioned);
    expect(() => validateSignedTransaction(original, original, wallet.publicKey.toBase58())).toThrow(/invalid/);
  });

  it("never refreshes a partially signed transaction", async () => {
    const { original } = fixture(versioned);
    const tx = VersionedTransaction.deserialize(Buffer.from(original, "base64"));
    const fetch = vi.fn();
    vi.stubGlobal("fetch", fetch);
    expect(await refreshBlockhash(tx)).toBe(false);
    expect(tx.message.recentBlockhash).toBe(hash);
    expect(fetch).not.toHaveBeenCalled();
  });
});

it("names the instructions a wallet added when it changes a transaction", () => {
  const wallet = Keypair.generate();
  const program = new PublicKey(new Uint8Array(32).fill(8));
  const call = { programId: program, keys: [], data: Buffer.from([1]) };
  const original = encode(new Transaction({ feePayer: wallet.publicKey, recentBlockhash: hash }).add(call));
  // What Phantom does to a transaction that declares no compute budget.
  const signed = new Transaction({ feePayer: wallet.publicKey, recentBlockhash: hash })
    .add(ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 1000 }), call);
  signed.partialSign(wallet);
  expect(() => validateSignedTransaction(original, encode(signed), wallet.publicKey.toBase58())).toThrow(/changed/);
  expect(describeTransactionChange(original, encode(signed))).toBe(
    `requested [${program.toBase58()}(|01)], signed [${ComputeBudgetProgram.programId.toBase58()}(|03e803000000000000), `
    + `${program.toBase58()}(|01)], same blockhash`);
});

describe("a wallet that alone signs and pays may set its own fee", () => {
  const program = new PublicKey(new Uint8Array(32).fill(8));
  const account = new PublicKey(new Uint8Array(32).fill(9));
  const call = (data = [1]) => ({ programId: program, keys: [{ pubkey: account, isSigner: false, isWritable: true }], data: Buffer.from(data) });
  const budget = (microLamports: number) => [
    ComputeBudgetProgram.setComputeUnitLimit({ units: 100_000 }),
    ComputeBudgetProgram.setComputeUnitPrice({ microLamports }),
  ];
  const build = (wallet: Keypair, instructions: Parameters<Transaction["add"]>) =>
    new Transaction({ feePayer: wallet.publicKey, recentBlockhash: hash }).add(...instructions);
  const lenient = { walletMayAdjustFees: true };

  it("accepts Solflare replacing the requested priority fee", () => {
    const wallet = Keypair.generate();
    const original = encode(build(wallet, [...budget(0), call()]));
    const signed = build(wallet, [...budget(50_000), call()]);
    signed.partialSign(wallet);
    expect(() => validateSignedTransaction(original, encode(signed), wallet.publicKey.toBase58())).toThrow(/changed/);
    expect(() => validateSignedTransaction(original, encode(signed), wallet.publicKey.toBase58(), lenient)).not.toThrow();
  });

  it("accepts Phantom adding a priority fee", () => {
    const wallet = Keypair.generate();
    const original = encode(build(wallet, [call()]));
    const signed = build(wallet, [...budget(50_000), call()]);
    signed.partialSign(wallet);
    expect(() => validateSignedTransaction(original, encode(signed), wallet.publicKey.toBase58(), lenient)).not.toThrow();
  });

  it("still rejects a changed program call or a missing signature", () => {
    const wallet = Keypair.generate();
    const original = encode(build(wallet, [...budget(0), call()]));
    const changed = build(wallet, [...budget(0), call([2])]);
    changed.partialSign(wallet);
    expect(() => validateSignedTransaction(original, encode(changed), wallet.publicKey.toBase58(), lenient)).toThrow(/changed/);
    const unsigned = build(wallet, [...budget(50_000), call()]);
    expect(() => validateSignedTransaction(original, encode(unsigned), wallet.publicKey.toBase58(), lenient)).toThrow(/invalid/);
  });

  it("does not apply when another signer is on the transaction", () => {
    const wallet = Keypair.generate();
    const server = Keypair.generate();
    const cosigned = (microLamports: number) => build(wallet, [...budget(microLamports),
      { programId: program, keys: [{ pubkey: server.publicKey, isSigner: true, isWritable: false }], data: Buffer.from([1]) }]);
    const original = encode(cosigned(0));
    const signed = cosigned(50_000);
    signed.partialSign(wallet);
    expect(() => validateSignedTransaction(original, encode(signed), wallet.publicKey.toBase58(), lenient)).toThrow(/changed/);
  });
});

it("refuses signing after the extension switches accounts", () => {
  expect(() => assertWalletAddress("another", "expected")).toThrow(/account changed/);
});

it("validates message signatures against the connected wallet and exact message", () => {
  const wallet = Keypair.generate();
  const message = Buffer.from("xfchess:consent:test");
  const signature = Buffer.from(nacl.sign.detached(message, wallet.secretKey)).toString("base64");
  expect(() => validateMessageSignature(message.toString("base64"), signature, wallet.publicKey.toBase58())).not.toThrow();
  expect(() => validateMessageSignature(Buffer.from("changed").toString("base64"), signature, wallet.publicKey.toBase58())).toThrow(/invalid/);
});

it("clears the timeout after a successful provider call", async () => {
  vi.useFakeTimers();
  await withTimeout(Promise.resolve("signed"), 60000, "Signature");
  expect(vi.getTimerCount()).toBe(0);
});
