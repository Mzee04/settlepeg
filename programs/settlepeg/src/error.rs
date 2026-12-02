use anchor_lang::prelude::*;

#[error_code]
pub enum SettlePegError {
    #[msg("Market is not in the required phase for this action")]
    WrongPhase,
    #[msg("TAS quoting is closed: the fixing cutoff has passed")]
    QuotingClosed,
    #[msg("Basis ticks exceed the market's max basis")]
    BasisOutOfRange,
    #[msg("Quantity must be greater than zero")]
    ZeroQuantity,
    #[msg("Insufficient free margin")]
    InsufficientMargin,
    #[msg("Order book side is full")]
    BookFull,
    #[msg("Fill log is full")]
    FillLogFull,
    #[msg("Order would trade against your own resting order")]
    SelfTrade,
    #[msg("Order not found")]
    OrderNotFound,
    #[msg("Signer does not own this order")]
    NotOrderOwner,
    #[msg("Fixing window has not started yet")]
    FixingNotStarted,
    #[msg("Observation is outside the declared fixing window")]
    OutsideFixingWindow,
    #[msg("Only one observation per slot is allowed")]
    DuplicateObservationSlot,
    #[msg("Observation buffer is full")]
    ObservationBufferFull,
    #[msg("Fixing window has not ended yet")]
    FixingWindowOpen,
    #[msg("Not enough observations to publish an official print")]
    NotEnoughObservations,
    #[msg("Official print already published and is immutable: restatement rejected")]
    PrintAlreadyPublished,
    #[msg("Fill not found")]
    FillNotFound,
    #[msg("Fill already converted")]
    FillAlreadyConverted,
    #[msg("Margin account does not match the fill counterparty")]
    CounterpartyMismatch,
    #[msg("Converted entry price would be non-positive")]
    NonPositiveEntry,
    #[msg("Account is healthy and cannot be liquidated")]
    AccountHealthy,
    #[msg("No open position")]
    NoPosition,
    #[msg("Unauthorized signer")]
    Unauthorized,
    #[msg("Invalid price")]
    InvalidPrice,
    #[msg("Invalid market configuration")]
    InvalidConfig,
    #[msg("Arithmetic overflow")]
    MathOverflow,
    #[msg("Cannot liquidate yourself")]
    SelfLiquidation,
}
