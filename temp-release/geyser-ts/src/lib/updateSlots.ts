import type { BankRef } from '@validators-dao/solana-stream-sdk'

const toSlotNumber = (value: unknown): number | null => {
  if (typeof value !== 'string' && typeof value !== 'number') {
    return null
  }
  const slot = Number(value)
  return Number.isFinite(slot) ? slot : null
}

export const getUpdateSlot = (update: any): number | null => {
  return (
    toSlotNumber(update?.transaction?.slot) ??
    toSlotNumber(update?.account?.slot) ??
    toSlotNumber(update?.transactionStatus?.slot) ??
    toSlotNumber(update?.slot?.slot) ??
    toSlotNumber(update?.block?.slot) ??
    toSlotNumber(update?.blockMeta?.slot) ??
    toSlotNumber(update?.entry?.slot) ??
    toSlotNumber(update?.blockFooter?.slot) ??
    toSlotNumber(update?.entryUpdateParent?.slot)
  )
}

/** The bank that an account write, transaction or entry belongs to, read from the message. */
export const getUpdateBank = (update: any): BankRef | null => {
  const content =
    update?.transaction ??
    update?.account ??
    update?.transactionStatus ??
    update?.entry
  return content?.slot == null || content.bankId == null ? null : content
}
