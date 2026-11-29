# Core concepts

## Why this exists

- Goal: collect and move funds on-chain, with rules (triggers) that act on wallets, such as sweeping deposits or topping up gas.
- For that it needs one consistent balance for each address and asset, good enough for a third party to do accounting on.
- Chains differ, so a node cannot simply be asked for a balance:
  - Bitcoin holds coins (UTXO). EVM chains, Solana and Tron hold account balances.
  - Ethereum/BNB and Solana can give a balance at a final block. Bitcoin has no balance call at all, only coins.
- Only watched wallets are indexed: a block keeps just their legs, so no full copy of the chain is needed.
- So the server reads block by block and keeps legs. That is costly on fast chains like Solana, so a gap below the read line is settled from a balance read wherever the chain has one.
- A customer cares about two moments:
  - **pending**: money is on the way. It is either seen in a block above the confirmed line, or is our own signed payment. Good for fast notifications, but it can still be undone.
  - **confirmed**: at or below the confirmed line, it has happened. A third party can book it: payment done, money arrived.
- The confirmed line is the contract. Accounting may trust everything at or below it. Everything above it is information only.

## Glossary

- **tip**: the newest block a node reports.
- **confirmed line**: `tip − confirmations`. Blocks at or below it are confirmed (final). Blocks above it are pending.
- **read line**: no block below it is read.
- **index**: a followed asset of one address, or a sent transaction.
- **leg**: one asset moved for one address: received, spent, burned, minted, fee, reward or adjustment.
- **adjustment**: a leg with no block that corrects an index's total.
- **settle**: read the chain's balance at a confirmed block and write one adjustment.
- **jump**: restart an index at the read line, on chains with no balance reads.
- **pending payment**: a send we signed and recorded that is not confirmed yet.
- **node**: one RPC endpoint.
- **route**: the nodes chosen for one RPC method.

## Indexing

- An index moves forward one block at a time, with no gaps. A gap below the read line is never replayed, only settled or jumped.
- A step reads from the lowest next block of any index, else from the last kept block. Blocks are kept up to the tip, so pending ones too.
- Read line:
  - Ethereum/BNB: confirmed line + 1.
  - Solana: a fixed depth below the tip.
  - Bitcoin/Tron: a configured depth below the tip, or none.
- A kept block holds only legs of watched addresses. Every index it applies to advances to it, even if the block holds nothing for that index.
- On Ethereum/BNB/Solana a new index starts below the read line, so its first step settles it.
- Settle at confirmed block S: `adjustment = chain balance(S) − stored total(S)`. Reading goes on from S+1.
- Why it works: the stored total now equals the chain's balance at S. Later legs build on it, so the balance is right even with history missing.
- Jump: restart at the read line, write off the coins still shown as unspent, and forget pending payments.

## Balances

- Mined legs carry running totals. A balance is the total at the right leg, cut at the confirmed line or not. Every balance is null before the index's first block.
- `balance_confirmed`: total at the last mined leg at or below the confirmed line. Safe to book.
- `balance_confirmed_received` / `_sent`: that leg's confirmed sums (USD too, priced when kept). Adjustments count in neither.
- `balance_confirmed_spendable = confirmed − outgoing pending − outgoing mined above the confirmed line`. Sends and triggers spend only this.
- `balance_pending = newest mined total (any block) + all pending legs`. Information only: it can still be undone.

## Reorgs

- A kept block the chain no longer has is deleted, together with everything above it. Pending history can change. Confirmed history should not.
- Detection: runs must link by parent hash, and the last kept block must still match the chain.
- Walk down: delete one block per step until the chain matches.
- Undone in one write:
  - others' transactions, legs and adjustments are deleted;
  - our payments go back to pending and keep holding their funds.
- Beyond the confirmed line (rare): an index pushed below the read line is settled or jumped again, so its confirmed balance matches the chain again.

## Broadcasting

- The job repeats until the payment is confirmed, meaning indexed at or below the confirmed line. It ends early only when every node refuses it, or when it lands reverted.
- Not the end:
  - mined but still pending, because a reorg can undo it;
  - accepted by a node.
- Once signed and recorded there is no way back:
  - transient errors never end the job;
  - reruns never sign again;
  - new versions come only from a bump, a cancel or a renew.
- **Build:** lock the sender and sign. One write records the pending payment, its legs, the funds check and its index.
- **Send:** once, to every node. Accepted or unsure counts as sent.
- **Watch:** each check reads every version's index. Once a version is too old to read by blocks, it is looked up by hash.
- **Missing** (not found through the confirmed line): resend, later bump the fee, then cancel.
- Outcomes:
  - `final`: a version is confirmed. The payment is done.
  - `reverted`: a version was confirmed but failed, so only its fee was paid.
  - `refused`: every node refused the first send.
  - `cancelled`: a cancel was confirmed, so the payment never happens.
  - `expired` (Solana): every version expired and none could be renewed.
  - `forgotten`: its index was given up, after a jump or on a chain with no lookup by hash.
- End: versions never mined are deleted, which frees their funds and coins. The job keeps the outcome and every txid.

## Legs and pending payments

- A leg belongs to one index. Confirmed totals count only mined legs at or below the confirmed line, and adjustments.
- Pending legs exist only for our own payments. They have no block and no total, and become mined legs when their block is kept.
- A payment is refused at recording if `spendable − amount taken < 0`. That way pending payments never spend the same funds twice.
- Pending payments are deleted at job end, when a bump replaces them, or on expiry. A reorg never deletes them, it only makes them pending again.

## Skipped and pruned blocks

- Skipped means never produced. Pruned means the node no longer serves it. Only a pruned block stops an index.
- Solana skips slots, and blocks still link across the gaps.
- Pruned: a binary search finds the first block the node serves. An unstarted index starts there, and a started one becomes `no_data`.
- Old blocks without legs or transactions are deleted, but the newest one is always kept.

## Networks, nodes and routes

- A node is picked on every call. Correctness never trusts one node.
- Selection order: the healthy node with the highest tip, then stored order, then lagging nodes, then demoted nodes.
- Demotion: 3 failures in a row, or 1 rate limit. It lasts until the node answers, or 10 block times (at least 30 s).
- Turned off, and back on only by hand: refused keys, unknown paths, server errors, plan limits, wrong chain.
- Routes: one method goes round-robin over its nodes. A broadcast reaches every node.
- Disagreeing nodes: runs must link, and a kept position holds only one block.
- Reconcile (Ethereum/BNB/Solana): mined legs above the confirmed line are deleted, and the next step settles the index from the chain's balance.
