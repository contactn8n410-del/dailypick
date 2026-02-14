use solana_program::{
    account_info::{next_account_info, AccountInfo},
    clock::Clock,
    entrypoint,
    entrypoint::ProgramResult,
    hash,
    instruction::{AccountMeta, Instruction},
    program::invoke_signed,
    program_error::ProgramError,
    pubkey::Pubkey,
    rent::Rent,
    system_instruction,
    sysvar::Sysvar,
};

solana_program::declare_id!("DHTKo8hjZ71f5GCHyjoJFX5Nx16LCJ1jRMvpYSudzQmy");

pub const STATE_SEED: &[u8] = b"state";
pub const HOLDERS_SEED: &[u8] = b"holders";
pub const MINT_AUTH_SEED: &[u8] = b"mint_authority";
pub const COMMIT_SEED: &[u8] = b"commit";

const IX_INITIALIZE: u8 = 0;
const IX_COMMIT_EPOCH: u8 = 1;
const IX_PROCESS_EPOCH: u8 = 2;
const IX_INIT_EXTRA_METAS: u8 = 3;

/// SPL Transfer Hook Execute discriminator
/// hash("spl-transfer-hook-interface:execute")[:8]
const SPL_EXECUTE_DISC: [u8; 8] = [105, 37, 101, 197, 75, 251, 102, 26];

// ============================================================================
// State (manual serialization)
// ============================================================================

pub struct TokenState {
    pub authority: Pubkey,
    pub mint: Pubkey,
    pub max_supply: u64,
    pub total_minted: u64,
    pub reward_fraction_bps: u16,
    pub epoch_duration: u64,
    pub epoch_start: u64,
    pub current_epoch_volume: u64,
    pub last_epoch_processed: u64,
    pub rewards_distributed: u64,
    pub reward_active: bool,
    pub bump: u8,
    pub mint_auth_bump: u8,
}

impl TokenState {
    pub const SIZE: usize = 32 + 32 + 8 + 8 + 2 + 8 + 8 + 8 + 8 + 8 + 1 + 1 + 1;

    pub fn read(d: &[u8]) -> Result<Self, ProgramError> {
        if d.len() < Self::SIZE { return Err(ProgramError::InvalidAccountData); }
        let mut o = 0;
        macro_rules! pk { () => {{ let p = Pubkey::from(<[u8;32]>::try_from(&d[o..o+32]).unwrap()); o += 32; p }}; }
        macro_rules! u64 { () => {{ let v = u64::from_le_bytes(d[o..o+8].try_into().unwrap()); o += 8; v }}; }
        macro_rules! u16 { () => {{ let v = u16::from_le_bytes(d[o..o+2].try_into().unwrap()); o += 2; v }}; }
        macro_rules! u8 { () => {{ let v = d[o]; o += 1; v }}; }
        Ok(Self {
            authority: pk!(), mint: pk!(), max_supply: u64!(), total_minted: u64!(),
            reward_fraction_bps: u16!(), epoch_duration: u64!(), epoch_start: u64!(),
            current_epoch_volume: u64!(), last_epoch_processed: u64!(), rewards_distributed: u64!(),
            reward_active: u8!() != 0, bump: u8!(), mint_auth_bump: u8!(),
        })
    }

    pub fn write(&self, d: &mut [u8]) {
        let mut o = 0;
        macro_rules! wpk { ($v:expr) => {{ d[o..o+32].copy_from_slice($v.as_ref()); o += 32; }}; }
        macro_rules! w64 { ($v:expr) => {{ d[o..o+8].copy_from_slice(&$v.to_le_bytes()); o += 8; }}; }
        macro_rules! w16 { ($v:expr) => {{ d[o..o+2].copy_from_slice(&$v.to_le_bytes()); o += 2; }}; }
        macro_rules! w8 { ($v:expr) => {{ d[o] = $v; o += 1; }}; }
        wpk!(self.authority); wpk!(self.mint); w64!(self.max_supply); w64!(self.total_minted);
        w16!(self.reward_fraction_bps); w64!(self.epoch_duration); w64!(self.epoch_start);
        w64!(self.current_epoch_volume); w64!(self.last_epoch_processed); w64!(self.rewards_distributed);
        w8!(self.reward_active as u8); w8!(self.bump); w8!(self.mint_auth_bump);
    }
}

pub struct EpochCommit {
    pub epoch: u64,
    pub committer: Pubkey,
    pub commitment: [u8; 32],
    pub commit_slot: u64,
    pub revealed: bool,
    pub bump: u8,
}

impl EpochCommit {
    pub const SIZE: usize = 8 + 32 + 32 + 8 + 1 + 1;

    pub fn read(d: &[u8]) -> Result<Self, ProgramError> {
        if d.len() < Self::SIZE { return Err(ProgramError::InvalidAccountData); }
        let mut o = 0;
        let epoch = u64::from_le_bytes(d[o..o+8].try_into().unwrap()); o += 8;
        let committer = Pubkey::from(<[u8;32]>::try_from(&d[o..o+32]).unwrap()); o += 32;
        let mut commitment = [0u8; 32]; commitment.copy_from_slice(&d[o..o+32]); o += 32;
        let commit_slot = u64::from_le_bytes(d[o..o+8].try_into().unwrap()); o += 8;
        let revealed = d[o] != 0; o += 1;
        let bump = d[o];
        Ok(Self { epoch, committer, commitment, commit_slot, revealed, bump })
    }

    pub fn write(&self, d: &mut [u8]) {
        let mut o = 0;
        d[o..o+8].copy_from_slice(&self.epoch.to_le_bytes()); o += 8;
        d[o..o+32].copy_from_slice(self.committer.as_ref()); o += 32;
        d[o..o+32].copy_from_slice(&self.commitment); o += 32;
        d[o..o+8].copy_from_slice(&self.commit_slot.to_le_bytes()); o += 8;
        d[o] = self.revealed as u8; o += 1;
        d[o] = self.bump;
    }
}

// Holders: [count:u32][bump:u8][pubkeys...]
const HL_HDR: usize = 5;
fn hl_count(d: &[u8]) -> u32 { u32::from_le_bytes(d[0..4].try_into().unwrap()) }
fn hl_bump(d: &[u8]) -> u8 { d[4] }
fn hl_get(d: &[u8], i: usize) -> Pubkey { let o = HL_HDR + i*32; Pubkey::from(<[u8;32]>::try_from(&d[o..o+32]).unwrap()) }
fn hl_set(d: &mut [u8], i: usize, pk: &Pubkey) { let o = HL_HDR + i*32; d[o..o+32].copy_from_slice(pk.as_ref()); }
fn hl_write_hdr(d: &mut [u8], count: u32, bump: u8) { d[0..4].copy_from_slice(&count.to_le_bytes()); d[4] = bump; }
fn hl_find(d: &[u8], count: u32, pk: &Pubkey) -> Option<usize> {
    let b = pk.as_ref();
    for i in 0..count as usize { let o = HL_HDR + i*32; if &d[o..o+32] == b { return Some(i); } }
    None
}

// ============================================================================
// ExtraAccountMetaList manual layout
// ============================================================================
// TLV format: [disc:8][length:4][count:4][metas...]
// Each ExtraAccountMeta: 35 bytes (1 + 1 + 32 + 1)
// For seed-based: [1(PDA marker)][is_signer:1][is_writable:1][...seed_config...]
// This is complex - let me use spl crates only for init, but inline the discriminator

// Actually, we need spl-tlv-account-resolution for ExtraAccountMetaList::init.
// Let's keep using it only for init_extra_account_metas.
// For the execute discriminator, we hardcode it above.

// ============================================================================
// Entrypoint
// ============================================================================

entrypoint!(process_instruction);

pub fn process_instruction(
    program_id: &Pubkey,
    accounts: &[AccountInfo],
    data: &[u8],
) -> ProgramResult {
    if data.len() >= 8 && data[..8] == SPL_EXECUTE_DISC {
        return process_execute(program_id, accounts, &data[8..]);
    }
    if data.is_empty() { return Err(ProgramError::InvalidInstructionData); }
    match data[0] {
        IX_INITIALIZE => process_initialize(program_id, accounts, &data[1..]),
        IX_COMMIT_EPOCH => process_commit_epoch(program_id, accounts, &data[1..]),
        IX_PROCESS_EPOCH => process_process_epoch(program_id, accounts, &data[1..]),
        IX_INIT_EXTRA_METAS => process_init_extra_account_metas(program_id, accounts),
        _ => Err(ProgramError::InvalidInstructionData),
    }
}

// ============================================================================
// Initialize
// ============================================================================

fn process_initialize(program_id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let iter = &mut accounts.iter();
    let authority = next_account_info(iter)?;
    let mint = next_account_info(iter)?;
    let authority_token_account = next_account_info(iter)?;
    let mint_authority = next_account_info(iter)?;
    let token_state_info = next_account_info(iter)?;
    let holders_list_info = next_account_info(iter)?;
    let token_program = next_account_info(iter)?;
    let system_program = next_account_info(iter)?;

    if !authority.is_signer { return Err(ProgramError::MissingRequiredSignature); }
    if data.len() < 26 { return Err(ProgramError::InvalidInstructionData); }

    let max_supply = u64::from_le_bytes(data[0..8].try_into().unwrap());
    let initial_supply = u64::from_le_bytes(data[8..16].try_into().unwrap());
    let reward_fraction_bps = u16::from_le_bytes(data[16..18].try_into().unwrap());
    let epoch_duration = u64::from_le_bytes(data[18..26].try_into().unwrap());

    if max_supply == 0 || initial_supply > max_supply || reward_fraction_bps == 0 || reward_fraction_bps > 10000 || epoch_duration == 0 {
        return Err(ProgramError::InvalidArgument);
    }

    let (state_pda, state_bump) = Pubkey::find_program_address(&[STATE_SEED], program_id);
    let (holders_pda, holders_bump) = Pubkey::find_program_address(&[HOLDERS_SEED], program_id);
    let (mint_auth_pda, mint_auth_bump) = Pubkey::find_program_address(&[MINT_AUTH_SEED], program_id);

    if *token_state_info.key != state_pda || *holders_list_info.key != holders_pda || *mint_authority.key != mint_auth_pda {
        return Err(ProgramError::InvalidSeeds);
    }

    let clock = Clock::get()?;
    let rent = Rent::get()?;

    invoke_signed(
        &system_instruction::create_account(authority.key, &state_pda, rent.minimum_balance(TokenState::SIZE), TokenState::SIZE as u64, program_id),
        &[authority.clone(), token_state_info.clone(), system_program.clone()],
        &[&[STATE_SEED, &[state_bump]]],
    )?;

    let holders_size = HL_HDR + 32 * 100;
    invoke_signed(
        &system_instruction::create_account(authority.key, &holders_pda, rent.minimum_balance(holders_size), holders_size as u64, program_id),
        &[authority.clone(), holders_list_info.clone(), system_program.clone()],
        &[&[HOLDERS_SEED, &[holders_bump]]],
    )?;

    let state = TokenState {
        authority: *authority.key, mint: *mint.key, max_supply, total_minted: initial_supply,
        reward_fraction_bps, epoch_duration, epoch_start: clock.unix_timestamp as u64,
        current_epoch_volume: 0, last_epoch_processed: 0, rewards_distributed: 0,
        reward_active: initial_supply < max_supply, bump: state_bump, mint_auth_bump,
    };
    state.write(&mut token_state_info.data.borrow_mut());
    hl_write_hdr(&mut holders_list_info.data.borrow_mut(), 0, holders_bump);

    if initial_supply > 0 {
        invoke_signed(
            &mint_to_ix(token_program.key, mint.key, authority_token_account.key, &mint_auth_pda, initial_supply),
            &[mint.clone(), authority_token_account.clone(), mint_authority.clone()],
            &[&[MINT_AUTH_SEED, &[mint_auth_bump]]],
        )?;
    }
    Ok(())
}

// ============================================================================
// Execute (Transfer Hook)
// ============================================================================

fn process_execute(program_id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let iter = &mut accounts.iter();
    let source_token = next_account_info(iter)?;
    let _mint = next_account_info(iter)?;
    let destination_token = next_account_info(iter)?;
    let _source_authority = next_account_info(iter)?;
    let _extra_account_metas = next_account_info(iter)?;
    let token_state_info = next_account_info(iter)?;
    let holders_list_info = next_account_info(iter)?;

    if data.len() < 8 { return Err(ProgramError::InvalidInstructionData); }
    let amount = u64::from_le_bytes(data[0..8].try_into().unwrap());

    if token_state_info.owner != program_id || holders_list_info.owner != program_id {
        return Err(ProgramError::IllegalOwner);
    }

    {
        let mut sd = token_state_info.data.borrow_mut();
        let mut s = TokenState::read(&sd)?;
        s.current_epoch_volume = s.current_epoch_volume.checked_add(amount).ok_or(ProgramError::ArithmeticOverflow)?;
        s.write(&mut sd);
    }

    {
        let dd = destination_token.data.borrow();
        if dd.len() < 72 { return Err(ProgramError::InvalidAccountData); }
        let dest_owner = Pubkey::from(<[u8;32]>::try_from(&dd[32..64]).unwrap());
        let dest_amount = u64::from_le_bytes(dd[64..72].try_into().unwrap());
        drop(dd);

        let mut hd = holders_list_info.data.borrow_mut();
        let mut count = hl_count(&hd);
        let bump = hl_bump(&hd);

        if dest_amount == amount && hl_find(&hd, count, &dest_owner).is_none() {
            hl_set(&mut hd, count as usize, &dest_owner);
            count += 1;
        }

        let sd = source_token.data.borrow();
        if sd.len() >= 72 {
            let src_owner = Pubkey::from(<[u8;32]>::try_from(&sd[32..64]).unwrap());
            let src_amount = u64::from_le_bytes(sd[64..72].try_into().unwrap());
            drop(sd);
            if src_amount == 0 {
                if let Some(idx) = hl_find(&hd, count, &src_owner) {
                    let last = (count - 1) as usize;
                    if idx != last { let pk = hl_get(&hd, last); hl_set(&mut hd, idx, &pk); }
                    count -= 1;
                }
            }
        }
        hl_write_hdr(&mut hd, count, bump);
    }
    Ok(())
}

// ============================================================================
// Commit Epoch
// ============================================================================

fn process_commit_epoch(program_id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let iter = &mut accounts.iter();
    let committer = next_account_info(iter)?;
    let token_state_info = next_account_info(iter)?;
    let epoch_commit_info = next_account_info(iter)?;
    let system_program = next_account_info(iter)?;

    if !committer.is_signer { return Err(ProgramError::MissingRequiredSignature); }
    if data.len() < 32 { return Err(ProgramError::InvalidInstructionData); }
    let mut commitment = [0u8; 32];
    commitment.copy_from_slice(&data[0..32]);

    let state = TokenState::read(&token_state_info.data.borrow())?;
    if !state.reward_active { return Err(ProgramError::InvalidArgument); }

    let clock = Clock::get()?;
    let current_epoch = (clock.unix_timestamp as u64 - state.epoch_start) / state.epoch_duration;
    if current_epoch <= state.last_epoch_processed { return Err(ProgramError::InvalidArgument); }

    let (commit_pda, commit_bump) = Pubkey::find_program_address(&[COMMIT_SEED], program_id);
    if *epoch_commit_info.key != commit_pda { return Err(ProgramError::InvalidSeeds); }

    if epoch_commit_info.lamports() == 0 {
        let rent = Rent::get()?;
        invoke_signed(
            &system_instruction::create_account(committer.key, &commit_pda, rent.minimum_balance(EpochCommit::SIZE), EpochCommit::SIZE as u64, program_id),
            &[committer.clone(), epoch_commit_info.clone(), system_program.clone()],
            &[&[COMMIT_SEED, &[commit_bump]]],
        )?;
    } else {
        let existing = EpochCommit::read(&epoch_commit_info.data.borrow())?;
        if existing.epoch == current_epoch { return Err(ProgramError::InvalidArgument); }
    }

    let c = EpochCommit { epoch: current_epoch, committer: *committer.key, commitment, commit_slot: clock.slot, revealed: false, bump: commit_bump };
    c.write(&mut epoch_commit_info.data.borrow_mut());
    Ok(())
}

// ============================================================================
// Process Epoch
// ============================================================================

fn process_process_epoch(program_id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let iter = &mut accounts.iter();
    let _caller = next_account_info(iter)?;
    let token_state_info = next_account_info(iter)?;
    let holders_list_info = next_account_info(iter)?;
    let epoch_commit_info = next_account_info(iter)?;
    let mint = next_account_info(iter)?;
    let mint_authority = next_account_info(iter)?;
    let recipient_token_account = next_account_info(iter)?;
    let slot_hashes = next_account_info(iter)?;
    let token_program = next_account_info(iter)?;

    if data.len() < 4 { return Err(ProgramError::InvalidInstructionData); }
    let slen = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
    if data.len() < 4 + slen { return Err(ProgramError::InvalidInstructionData); }
    let reveal_secret = &data[4..4 + slen];

    let mut state = TokenState::read(&token_state_info.data.borrow())?;
    if !state.reward_active { return Err(ProgramError::InvalidArgument); }

    let clock = Clock::get()?;
    let current_epoch = (clock.unix_timestamp as u64 - state.epoch_start) / state.epoch_duration;
    if current_epoch <= state.last_epoch_processed { return Err(ProgramError::InvalidArgument); }

    let mut commit = EpochCommit::read(&epoch_commit_info.data.borrow())?;
    if commit.epoch != current_epoch || commit.revealed || clock.slot <= commit.commit_slot {
        return Err(ProgramError::InvalidArgument);
    }
    if hash::hash(reveal_secret).to_bytes() != commit.commitment { return Err(ProgramError::InvalidArgument); }
    commit.revealed = true;
    commit.write(&mut epoch_commit_info.data.borrow_mut());

    let volume = state.current_epoch_volume;
    let hd = holders_list_info.data.borrow();
    let hcount = hl_count(&hd);

    if volume == 0 || hcount == 0 {
        drop(hd);
        state.last_epoch_processed = current_epoch;
        state.current_epoch_volume = 0;
        state.write(&mut token_state_info.data.borrow_mut());
        return Ok(());
    }

    let mut reward = volume.checked_mul(state.reward_fraction_bps as u64).ok_or(ProgramError::ArithmeticOverflow)? / 10000;
    let remaining = state.max_supply - state.total_minted;
    if reward > remaining { reward = remaining; }

    if reward == 0 {
        drop(hd);
        state.reward_active = false;
        state.last_epoch_processed = current_epoch;
        state.current_epoch_volume = 0;
        state.write(&mut token_state_info.data.borrow_mut());
        return Ok(());
    }

    let shd = slot_hashes.data.borrow();
    let chain: &[u8] = if shd.len() >= 20 { &shd[12..20] } else { &clock.slot.to_le_bytes() };
    let mut combined = reveal_secret.to_vec();
    combined.extend_from_slice(chain);
    let fh = hash::hash(&combined);
    let rv = u64::from_le_bytes(fh.to_bytes()[0..8].try_into().unwrap());
    let idx = (rv % hcount as u64) as usize;
    let recipient = hl_get(&hd, idx);
    drop(hd);
    drop(shd);

    let rd = recipient_token_account.data.borrow();
    if rd.len() < 64 { return Err(ProgramError::InvalidAccountData); }
    if Pubkey::from(<[u8;32]>::try_from(&rd[32..64]).unwrap()) != recipient { return Err(ProgramError::InvalidArgument); }
    drop(rd);

    let (mint_auth_pda, _) = Pubkey::find_program_address(&[MINT_AUTH_SEED], program_id);
    if *mint_authority.key != mint_auth_pda { return Err(ProgramError::InvalidSeeds); }

    invoke_signed(
        &mint_to_ix(token_program.key, mint.key, recipient_token_account.key, &mint_auth_pda, reward),
        &[mint.clone(), recipient_token_account.clone(), mint_authority.clone()],
        &[&[MINT_AUTH_SEED, &[state.mint_auth_bump]]],
    )?;

    state.total_minted = state.total_minted.checked_add(reward).ok_or(ProgramError::ArithmeticOverflow)?;
    state.rewards_distributed = state.rewards_distributed.checked_add(reward).ok_or(ProgramError::ArithmeticOverflow)?;
    state.last_epoch_processed = current_epoch;
    state.current_epoch_volume = 0;
    if state.total_minted >= state.max_supply { state.reward_active = false; }
    state.write(&mut token_state_info.data.borrow_mut());
    Ok(())
}

// ============================================================================
// Initialize Extra Account Metas
// ============================================================================

fn process_init_extra_account_metas(program_id: &Pubkey, accounts: &[AccountInfo]) -> ProgramResult {
    use spl_tlv_account_resolution::{account::ExtraAccountMeta, seeds::Seed, state::ExtraAccountMetaList};
    use spl_transfer_hook_interface::instruction::ExecuteInstruction;

    let iter = &mut accounts.iter();
    let payer = next_account_info(iter)?;
    let extra_info = next_account_info(iter)?;
    let mint = next_account_info(iter)?;
    let _token_program = next_account_info(iter)?;
    let system_program = next_account_info(iter)?;

    if !payer.is_signer { return Err(ProgramError::MissingRequiredSignature); }

    let (meta_pda, meta_bump) = Pubkey::find_program_address(&[b"extra-account-metas", mint.key.as_ref()], program_id);
    if *extra_info.key != meta_pda { return Err(ProgramError::InvalidSeeds); }

    let metas = vec![
        ExtraAccountMeta::new_with_seeds(&[Seed::Literal { bytes: STATE_SEED.to_vec() }], false, true)?,
        ExtraAccountMeta::new_with_seeds(&[Seed::Literal { bytes: HOLDERS_SEED.to_vec() }], false, true)?,
    ];

    let size = ExtraAccountMetaList::size_of(metas.len()).unwrap();
    let rent = Rent::get()?;

    invoke_signed(
        &system_instruction::create_account(payer.key, &meta_pda, rent.minimum_balance(size), size as u64, program_id),
        &[payer.clone(), extra_info.clone(), system_program.clone()],
        &[&[b"extra-account-metas", mint.key.as_ref(), &[meta_bump]]],
    )?;

    ExtraAccountMetaList::init::<ExecuteInstruction>(&mut extra_info.try_borrow_mut_data()?, &metas)?;
    Ok(())
}

// ============================================================================
// Helper
// ============================================================================

fn mint_to_ix(prog: &Pubkey, mint: &Pubkey, dest: &Pubkey, auth: &Pubkey, amount: u64) -> Instruction {
    let mut d = Vec::with_capacity(9);
    d.push(7u8);
    d.extend_from_slice(&amount.to_le_bytes());
    Instruction { program_id: *prog, accounts: vec![AccountMeta::new(*mint, false), AccountMeta::new(*dest, false), AccountMeta::new_readonly(*auth, true)], data: d }
}
