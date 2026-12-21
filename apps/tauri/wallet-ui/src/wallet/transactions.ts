import { Buffer } from "buffer";
import { ComputeBudgetProgram, Transaction, VersionedTransaction, type VersionedMessage } from "@solana/web3.js";
import nacl from "tweetnacl";
import bs58 from "bs58";

export function deserializeTransaction(bytes: Uint8Array): Transaction | VersionedTransaction {
  const transaction = VersionedTransaction.deserialize(bytes);
  return transaction.message.version === "legacy" ? Transaction.from(bytes) : transaction;
}

// A wallet may be the first signer of a bundle that the server co-signs later.
// Validate its approval below before accepting these partially signed bytes.
// Extensions return transactions built with their own copy of web3.js, so
// `instanceof` cannot tell the kinds apart: only a versioned one has `version`.
// A legacy one serialized with the defaults throws over the missing server signature.
export function serializeWalletTransaction(transaction: Transaction | VersionedTransaction): Uint8Array {
  return "version" in transaction
    ? transaction.serialize()
    : transaction.serialize({ requireAllSignatures: false, verifySignatures: false });
}

export function assertWalletAddress(actual: string | undefined, expected: string): void {
  if (actual !== expected) throw new Error("Your wallet account changed. Reconnect from the game before signing.");
}

export function validateMessageSignature(messageBase64: string, signedBase64: string, wallet: string): void {
  const signature = Buffer.from(signedBase64, "base64");
  if (signature.length !== 64 || !nacl.sign.detached.verify(Buffer.from(messageBase64, "base64"), signature, bs58.decode(wallet))) {
    throw new Error("The wallet returned an invalid message signature");
  }
}

const COMPUTE_BUDGET = ComputeBudgetProgram.programId.toBase58();

// Each instruction as program, resolved accounts and data. Compute-budget
// instructions are shown with their data, since fees are what wallets change.
function describeInstructions(message: VersionedMessage, skipComputeBudget: boolean): string[] {
  return message.compiledInstructions.flatMap(ix => {
    const program = message.staticAccountKeys[ix.programIdIndex]?.toBase58() ?? "?";
    if (skipComputeBudget && program === COMPUTE_BUDGET) return [];
    const accounts = ix.accountKeyIndexes.map(i =>
      `${message.staticAccountKeys[i]?.toBase58() ?? "?"}:${message.isAccountSigner(i) ? "s" : ""}${message.isAccountWritable(i) ? "w" : ""}`);
    return [`${program}(${accounts.join(" ")}|${Buffer.from(ix.data).toString("hex")})`];
  });
}

// True when the wallet alone signs and pays, and it changed only compute-budget
// instructions: the fee it pays is the wallet's call (Phantom adds a priority
// fee, Solflare replaces the one given). Every other instruction must match.
function onlyWalletFeesChanged(original: VersionedMessage, signed: VersionedMessage, wallet: string): boolean {
  const walletAlonePays = (message: VersionedMessage) => message.header.numRequiredSignatures === 1
    && message.staticAccountKeys[0]?.toBase58() === wallet && message.addressTableLookups.length === 0;
  if (!walletAlonePays(original) || !walletAlonePays(signed) || original.recentBlockhash !== signed.recentBlockhash) {
    return false;
  }
  const requested = describeInstructions(original, true);
  const returned = describeInstructions(signed, true);
  return requested.length === returned.length && requested.every((ix, i) => ix === returned[i]);
}

// For the bridge log when validateSignedTransaction refuses a result.
export function describeTransactionChange(originalBase64: string, signedBase64: string): string {
  try {
    const decode = (b64: string) => VersionedTransaction.deserialize(Buffer.from(b64, "base64")).message;
    const requested = decode(originalBase64);
    const signed = decode(signedBase64);
    const blockhash = requested.recentBlockhash === signed.recentBlockhash ? "same blockhash" : "blockhash changed";
    return `requested [${describeInstructions(requested, false).join(", ")}], signed [${describeInstructions(signed, false).join(", ")}], ${blockhash}`;
  } catch (e: any) {
    return `could not decode the transactions: ${e?.message || e}`;
  }
}

export function validateSignedTransaction(
  originalBase64: string,
  signedBase64: string,
  wallet: string,
  { walletMayAdjustFees = false }: { walletMayAdjustFees?: boolean } = {},
): void {
  const original = VersionedTransaction.deserialize(Buffer.from(originalBase64, "base64"));
  const signed = VersionedTransaction.deserialize(Buffer.from(signedBase64, "base64"));
  const message = original.message.serialize();
  if (!Buffer.from(message).equals(Buffer.from(signed.message.serialize()))) {
    if (!walletMayAdjustFees || !onlyWalletFeesChanged(original.message, signed.message, wallet)) {
      throw new Error("The wallet changed the requested transaction");
    }
    // The wallet is the only signer, so its signature over its own version is
    // the whole check.
    if (signed.signatures.length !== 1
      || !nacl.sign.detached.verify(signed.message.serialize(), signed.signatures[0], bs58.decode(wallet))) {
      throw new Error("The wallet returned an invalid or incomplete signature");
    }
    return;
  }
  const keys = original.message.staticAccountKeys;
  const required = original.message.header.numRequiredSignatures;
  const index = keys.slice(0, required).findIndex(key => key.toBase58() === wallet);
  if (index < 0 || signed.signatures.length !== required) throw new Error("This wallet is not a transaction signer");
  for (let i = 0; i < required; i++) {
    const previous = original.signatures[i];
    const signature = signed.signatures[i];
    // Verify this wallet and every supplied signature. An untouched placeholder
    // for another signer is allowed at this stage; the game client separately
    // restricts deferred signatures to its expected server session key.
    const deferred = i !== index && !previous.some(byte => byte !== 0)
      && !signature.some(byte => byte !== 0);
    if (!deferred && !nacl.sign.detached.verify(message, signature, keys[i].toBytes())) {
      throw new Error("The wallet returned an invalid or incomplete signature");
    }
    if (previous.some(byte => byte !== 0) && !Buffer.from(previous).equals(Buffer.from(signed.signatures[i]))) {
      throw new Error("The wallet replaced an existing signature");
    }
  }
}
